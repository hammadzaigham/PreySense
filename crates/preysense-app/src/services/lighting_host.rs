//! Demand-driven lighting work. All models keep the OEM controller's existing
//! discovery and write gates, including legacy WMI and HID-only targets.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use preysense_config::schema::DeviceLightingConfig;
use preysense_platform::frame_timer::{FrameTimer, FrameWait, FrameWake};
use preysense_contracts::lighting::{
    LightingRgb, LightingSinkConfig, LightingSinkKind, LightingSinkSyncMode,
};
use preysense_contracts::traits::LightingTransportSink;
use preysense_lighting::audio::{AudioSpectrum, BeatDetector, DemoAudio, LoopbackSpectrum};
use preysense_lighting::devices::{
    AcerEcHidBacklight, EcBacklightStatus, LightingDiscoveryState, OemLightingController,
    Win32HidTransportOpener,
};
use preysense_lighting::effects::{
    AnimationEffect, Effect, EffectContext, EffectRegistry, EffectSettings, Frame, MusicReaction,
    RGB_BLACK, Rgb, rgb_parse_hex, rgb_scale,
};
use preysense_lighting::engine::{EngineSinkConfig, KeyPressSource, UnifiedLightingEngine};
use preysense_lighting::key_hook::PreySenseKeyPressSource;
use preysense_lighting::layouts::FRAME_CELL_COUNT;
use preysense_lighting::screen_mirror::{ScreenCapture, WindowsScreenCapture};
use preysense_lighting::transports::LightingDeviceInfo;

use super::keyboard_activity::{InputClock, Win32InputClock};
use super::latest_background_worker::{CancellationToken, LatestBackgroundWorker};
use crate::lighting_device_state::SECONDARY_MODE_SYNC_WITH_KEYBOARD_VALUE;

/// Compact animation frame sent to `LightingHost` for live hardware playback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContinuousAnimFrame {
    pub hold_ms: u32,
    pub fade_ms: u32,
    pub cells: Vec<[u8; 3]>,
}

fn music_reaction_from_sync(music_sync: u8) -> MusicReaction {
    match music_sync {
        1 => MusicReaction::Beat,
        2 => MusicReaction::Speed,
        3 => MusicReaction::Pulse,
        _ => MusicReaction::None,
    }
}

fn write_anim_frame_cells(src: &ContinuousAnimFrame, out: &mut [Rgb; FRAME_CELL_COUNT]) {
    for (c, dst) in out.iter_mut().enumerate().take(FRAME_CELL_COUNT) {
        let rgb = src.cells.get(c).copied().unwrap_or([0, 0, 0]);
        *dst = Rgb::new(rgb[0], rgb[1], rgb[2]);
    }
}

/// Plays a sequence of 128-cell animation frames seamlessly through `UnifiedLightingEngine`
/// with optional audio reactivity (`0=None, 1=Beat, 2=Speed, 3=Pulse`) and zero heap
/// allocation inside `render()`.
struct CustomAnimationEffect {
    name: String,
    frames: Vec<ContinuousAnimFrame>,
    durations_sec: Vec<(f64, f64)>,
    total_sec: f64,
    elapsed_sec: f64,
    music: MusicReaction,
    beats: BeatDetector,
    band_scratch: [f32; 16],
    shown: [Rgb; FRAME_CELL_COUNT],
    from: [Rgb; FRAME_CELL_COUNT],
    level: f64,
    since_step: f64,
    step_fade: f64,
    step: usize,
}

impl CustomAnimationEffect {
    const LEVEL_SECONDS: f64 = 0.15;

    fn new(name: String, frames: Vec<ContinuousAnimFrame>, music_sync: u8) -> Option<Self> {
        if frames.is_empty() {
            return None;
        }
        let durations_sec: Vec<(f64, f64)> = frames
            .iter()
            .map(|f| {
                let fade = f.fade_ms as f64 / 1000.0;
                let hold = (f.hold_ms as f64 / 1000.0).max(0.017 - fade).max(0.0);
                (hold, fade)
            })
            .collect();
        let total_sec: f64 = durations_sec.iter().map(|(h, f)| h + f).sum();
        if total_sec <= 0.0 {
            return None;
        }
        let mut initial = [RGB_BLACK; FRAME_CELL_COUNT];
        write_anim_frame_cells(&frames[0], &mut initial);
        Some(Self {
            name,
            frames,
            durations_sec,
            total_sec,
            elapsed_sec: 0.0,
            music: music_reaction_from_sync(music_sync),
            beats: BeatDetector::new(),
            band_scratch: [0.0; 16],
            shown: initial,
            from: initial,
            level: 0.0,
            since_step: 0.0,
            step_fade: 0.0,
            step: 0,
        })
    }

    fn render_at_elapsed(&self, elapsed: f64, out: &mut [Rgb; FRAME_CELL_COUNT]) {
        let mut cursor = elapsed;
        let mut idx = 0usize;
        for (i, &(h, f)) in self.durations_sec.iter().enumerate() {
            let span = h + f;
            if cursor < span || i + 1 == self.durations_sec.len() {
                idx = i;
                break;
            }
            cursor -= span;
        }
        let (hold, fade) = self.durations_sec[idx];
        let from = &self.frames[idx];
        if cursor <= hold || fade <= 0.0 || self.frames.len() == 1 {
            write_anim_frame_cells(from, out);
        } else {
            let to = &self.frames[(idx + 1) % self.frames.len()];
            let t = ((cursor - hold) / fade).clamp(0.0, 1.0);
            for (c, dst) in out.iter_mut().enumerate().take(FRAME_CELL_COUNT) {
                let a = from.cells.get(c).copied().unwrap_or([0, 0, 0]);
                let b = to.cells.get(c).copied().unwrap_or([0, 0, 0]);
                let lerp = |u: u8, v: u8| -> u8 {
                    (u as f64 + (v as f64 - u as f64) * t)
                        .round()
                        .clamp(0.0, 255.0) as u8
                };
                *dst = Rgb::new(lerp(a[0], b[0]), lerp(a[1], b[1]), lerp(a[2], b[2]));
            }
        }
    }
}

impl Effect for CustomAnimationEffect {
    fn id(&self) -> &str {
        "custom_animation"
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn uses_audio(&self) -> bool {
        self.music != MusicReaction::None
    }

    fn is_continuous(&self) -> bool {
        self.frames.len() > 1 || self.music != MusicReaction::None
    }

    fn render(&mut self, frame: &mut Frame, ctx: &mut EffectContext<'_>) {
        if self.frames.is_empty() || self.total_sec <= 0.0 {
            return;
        }
        let dt = ctx.delta_time.clamp(0.0, 0.2);
        let mode = if ctx.audio.is_some() {
            self.music
        } else {
            MusicReaction::None
        };
        match mode {
            MusicReaction::Beat => {
                let audio = ctx.audio.as_deref_mut().expect("checked");
                audio.copy_bands(&mut self.band_scratch);
                let bass = audio.bass() as f64;
                self.step %= self.frames.len();
                if self.beats.update(bass, dt) {
                    self.step_fade = self.durations_sec[self.step].1;
                    self.from = self.shown;
                    self.step = (self.step + 1) % self.frames.len();
                    self.since_step = 0.0;
                } else {
                    self.since_step += dt;
                }
                let blend = if self.step_fade <= 0.0 {
                    1.0
                } else {
                    (self.since_step / self.step_fade).clamp(0.0, 1.0)
                };
                let to = &self.frames[self.step];
                let out = frame.cells_mut();
                if blend >= 1.0 {
                    write_anim_frame_cells(to, out);
                } else {
                    for (c, dst) in out.iter_mut().enumerate().take(FRAME_CELL_COUNT) {
                        let a = self.from[c];
                        let b = to.cells.get(c).copied().unwrap_or([0, 0, 0]);
                        let lerp = |u: u8, v: u8| -> u8 {
                            (u as f64 + (v as f64 - u as f64) * blend)
                                .round()
                                .clamp(0.0, 255.0) as u8
                        };
                        *dst = Rgb::new(lerp(a.r, b[0]), lerp(a.g, b[1]), lerp(a.b, b[2]));
                    }
                }
                self.shown = *frame.cells();
            }
            MusicReaction::Speed => {
                let audio = ctx.audio.as_deref_mut().expect("checked");
                audio.copy_bands(&mut self.band_scratch);
                let lvl = audio.level() as f64;
                self.level += (lvl - self.level) * (1.0 - (-dt / Self::LEVEL_SECONDS).exp());
                let rate = AnimationEffect::SLOWEST_RATE
                    + (AnimationEffect::FASTEST_RATE - AnimationEffect::SLOWEST_RATE)
                        * self.level.clamp(0.0, 1.0);
                self.elapsed_sec = (self.elapsed_sec + dt * rate) % self.total_sec;
                self.render_at_elapsed(self.elapsed_sec, frame.cells_mut());
            }
            MusicReaction::Pulse => {
                let audio = ctx.audio.as_deref_mut().expect("checked");
                audio.copy_bands(&mut self.band_scratch);
                let bass = audio.bass() as f64;
                self.elapsed_sec = (self.elapsed_sec + dt) % self.total_sec;
                self.render_at_elapsed(self.elapsed_sec, frame.cells_mut());
                let brightness = AnimationEffect::DIMMEST_PULSE
                    + (1.0 - AnimationEffect::DIMMEST_PULSE) * bass.clamp(0.0, 1.0);
                for slot in frame.cells_mut().iter_mut() {
                    if *slot != RGB_BLACK {
                        *slot = rgb_scale(*slot, brightness);
                    }
                }
            }
            MusicReaction::None => {
                self.elapsed_sec = (self.elapsed_sec + dt) % self.total_sec;
                self.render_at_elapsed(self.elapsed_sec, frame.cells_mut());
            }
        }
    }
}

/// Maps a stored 0–100 lighting speed percent to the software effect time multiplier.
pub(crate) fn effect_speed_multiplier(speed_percent: u32) -> f64 {
    (0.2 + (speed_percent.min(100) as f64 / 100.0) * 2.8).clamp(0.1, 4.0)
}

fn parse_effect_settings(cfg: &DeviceLightingConfig, zone_count: usize) -> EffectSettings {
    let parse = |hex: &str, fallback: Rgb| rgb_parse_hex(hex).unwrap_or(fallback);
    EffectSettings {
        color: parse(&cfg.color_hex, Rgb::new(0x00, 0xAE, 0xC7)),
        color2: parse(&cfg.secondary_color_hex, Rgb::new(255, 0, 128)),
        color3: parse(&cfg.third_color_hex, Rgb::new(140, 0, 255)),
        color4: parse(&cfg.fourth_color_hex, Rgb::new(0, 255, 60)),
        speed: effect_speed_multiplier(cfg.speed),
        auto_color: cfg.auto_color,
        zone_count: zone_count.clamp(1, 16),
        direction: cfg
            .direction
            .unwrap_or(i32::from(
                preysense_lighting::effects::DEFAULT_EFFECT_DIRECTION,
            ))
            .clamp(0, 5) as u8,
    }
}

fn resolve_overlay_effect(overlay_effect_id: Option<&str>) -> Option<Box<dyn Effect>> {
    let id = overlay_effect_id?.trim();
    if id.is_empty() {
        return None;
    }
    let fx = EffectRegistry::create(id)?;
    fx.works_as_overlay().then_some(fx)
}

fn build_overlay_settings(
    base: &EffectSettings,
    overlay_id: &str,
    overlay_colors: [&str; 4],
    overlay_auto_color: Option<bool>,
) -> EffectSettings {
    let multi_stop = overlay_id.eq_ignore_ascii_case("typ-paint");
    let c1 = rgb_parse_hex(overlay_colors[0]).unwrap_or(base.color2);
    let c2 = rgb_parse_hex(overlay_colors[1]).unwrap_or(c1);
    let c3 = rgb_parse_hex(overlay_colors[2]).unwrap_or(base.color3);
    let c4 = rgb_parse_hex(overlay_colors[3]).unwrap_or(base.color4);
    EffectSettings {
        color: c1,
        color2: if multi_stop { c2 } else { c1 },
        color3: if multi_stop { c3 } else { base.color3 },
        color4: if multi_stop { c4 } else { base.color4 },
        speed: base.speed,
        auto_color: overlay_auto_color.unwrap_or(base.auto_color),
        zone_count: base.zone_count,
        direction: base.direction,
    }
}

const DEFAULT_OVERLAY_COLORS: [&str; 4] = ["#FF0080", "#00AEC7", "#8C00FF", "#00FF3C"];

fn resolve_overlay_colors(saved: &[Option<String>; 4]) -> [&str; 4] {
    [
        saved[0].as_deref().unwrap_or(DEFAULT_OVERLAY_COLORS[0]),
        saved[1].as_deref().unwrap_or(DEFAULT_OVERLAY_COLORS[1]),
        saved[2].as_deref().unwrap_or(DEFAULT_OVERLAY_COLORS[2]),
        saved[3].as_deref().unwrap_or(DEFAULT_OVERLAY_COLORS[3]),
    ]
}

fn resolve_keyboard_zone_count(
    sinks: &[Box<dyn LightingTransportSink>],
    discovered: Option<&[LightingDeviceInfo]>,
) -> usize {
    if let Some(kb) = sinks
        .iter()
        .find(|s| s.kind() == LightingSinkKind::ZoneKeyboard)
    {
        return kb.led_count().clamp(1, 16);
    }
    if let Some(devices) = discovered
        && let Some(kb) = devices
            .iter()
            .find(|d| d.kind.eq_ignore_ascii_case("Keyboard"))
    {
        return if kb.leds.len() == 3 { 3 } else { 4 };
    }
    4
}

/// Software effect rendered on one secondary sink independently of the keyboard,
/// matching C# `LightingSinkSyncMode.IndependentSoftwareEffect` (Dynamic Bar only).
#[derive(Debug, Clone, PartialEq)]
struct IndependentSinkEffect {
    effect_id: String,
    settings: Box<DeviceLightingConfig>,
}

/// Secondary devices the continuous runner drives instead of firmware writes.
#[derive(Debug, Clone, Default)]
struct SecondarySinkPlan {
    synced: BTreeSet<String>,
    independent: BTreeMap<String, IndependentSinkEffect>,
}

/// Sink identity retained by the runner after the sink moves into the engine.
#[derive(Debug, Clone)]
struct PlannedSink {
    id: String,
    kind: LightingSinkKind,
    led_count: usize,
    max_fps: u32,
}

impl PlannedSink {
    fn of(sink: &dyn LightingTransportSink) -> Self {
        Self {
            id: sink.device_id().to_owned(),
            kind: sink.kind(),
            led_count: sink.led_count(),
            max_fps: sink.max_target_fps().max(1),
        }
    }
}

fn sink_matches_key(
    sink: &PlannedSink,
    key: &str,
    discovered: Option<&[LightingDeviceInfo]>,
) -> bool {
    let dev_id = sink.id.as_str();
    if key == dev_id {
        return true;
    }
    let logical_key = match sink.kind {
        LightingSinkKind::PerKeyKeyboard | LightingSinkKind::ZoneKeyboard => return false,
        LightingSinkKind::LightBar => "light_bar",
        LightingSinkKind::CoverLogo => "cover",
        LightingSinkKind::ModeKey => "turbo_key",
    };
    if key != logical_key {
        return false;
    }
    match discovered.and_then(|devices| resolve_target_device_id(logical_key, devices)) {
        Some(resolved) => resolved == dev_id,
        None => true,
    }
}

fn keyboard_sync_sink_config() -> EngineSinkConfig {
    EngineSinkConfig {
        base: LightingSinkConfig {
            sync_mode: LightingSinkSyncMode::SyncWithKeyboard,
            // Follow the engine brightness so live Fn updates reach every sink.
            brightness_percent: None,
            static_color: LightingRgb::BLACK,
            static_led_colors: None,
            hardware_mode_id: -1,
            hardware_color: LightingRgb::BLACK,
            hardware_speed_percent: 50,
            hardware_direction: 0,
            hardware_random_colors: false,
        },
        software_effect: None,
        software_settings: None,
    }
}

/// Engine configuration for one sink under the current plan, matching C#
/// `ProductionHardwareService.SyncAuxiliarySinkConfigs`. Sinks the runner does not
/// own stay `External` so firmware writes keep them.
fn plan_sink_config(
    sink: &PlannedSink,
    keyboard_driven: bool,
    plan: &SecondarySinkPlan,
    discovered: Option<&[LightingDeviceInfo]>,
    reuse: Option<Box<dyn Effect>>,
) -> EngineSinkConfig {
    let mut config = keyboard_sync_sink_config();
    let keyboard_kind = matches!(
        sink.kind,
        LightingSinkKind::PerKeyKeyboard | LightingSinkKind::ZoneKeyboard
    );
    if keyboard_kind {
        if !keyboard_driven {
            config.base.sync_mode = LightingSinkSyncMode::External;
        }
        return config;
    }
    if sink.kind == LightingSinkKind::LightBar
        && sink.led_count > 1
        && let Some(independent) = plan
            .independent
            .iter()
            .find(|(key, _)| sink_matches_key(sink, key, discovered))
            .map(|(_, effect)| effect)
        && let Some(effect) = reuse
            .filter(|fx| fx.id().eq_ignore_ascii_case(&independent.effect_id))
            .or_else(|| EffectRegistry::create(&independent.effect_id))
    {
        config.base.sync_mode = LightingSinkSyncMode::IndependentSoftwareEffect;
        config.base.brightness_percent = Some(independent.settings.brightness.min(100) as u8);
        config.software_settings =
            Some(parse_effect_settings(&independent.settings, sink.led_count));
        config.software_effect = Some(effect);
        return config;
    }
    let synced = plan
        .synced
        .iter()
        .any(|key| sink_matches_key(sink, key, discovered));
    if !(keyboard_driven && synced) {
        config.base.sync_mode = LightingSinkSyncMode::External;
    }
    config
}

/// How the host realizes a secondary device profile.
#[derive(Debug, Clone, PartialEq)]
enum SecondaryOwnership {
    Synced,
    Independent(String),
    Firmware,
}

fn secondary_ownership(
    device_id: &str,
    settings: &DeviceLightingConfig,
    discovered: Option<&[LightingDeviceInfo]>,
) -> SecondaryOwnership {
    if !settings.enabled {
        return SecondaryOwnership::Firmware;
    }
    if settings.sync_with_keyboard {
        return SecondaryOwnership::Synced;
    }
    match settings.software_effect_id.as_deref().map(str::trim) {
        Some(id)
            if !id.is_empty()
                && !is_keyboard_device_id(device_id, discovered)
                && EffectRegistry::create(id).is_some() =>
        {
            SecondaryOwnership::Independent(id.to_owned())
        }
        _ => SecondaryOwnership::Firmware,
    }
}

fn is_keyboard_device_id(device_id: &str, discovered: Option<&[LightingDeviceInfo]>) -> bool {
    device_id.eq_ignore_ascii_case("keyboard")
        || discovered.is_some_and(|list| {
            list.iter()
                .any(|d| d.id == device_id && d.kind.eq_ignore_ascii_case("Keyboard"))
        })
}

fn logical_key_for_device_id(
    device_id: &str,
    discovered: Option<&[LightingDeviceInfo]>,
) -> Option<&'static str> {
    match device_id {
        "light_bar" => return Some("light_bar"),
        "cover" => return Some("cover"),
        "turbo_key" => return Some("turbo_key"),
        _ => {}
    }
    let devices = discovered?;
    ["light_bar", "cover", "turbo_key"]
        .into_iter()
        .find(|&key| resolve_target_device_id(key, devices) == Some(device_id))
}

type KeyFactoryFn =
    Arc<dyn Fn() -> Result<Box<dyn KeyPressSource>, String> + Send + Sync + 'static>;
type AudioFactoryFn =
    Arc<dyn Fn() -> Result<Box<dyn AudioSpectrum>, String> + Send + Sync + 'static>;
type ScreenFactoryFn =
    Arc<dyn Fn() -> Result<Box<dyn ScreenCapture>, String> + Send + Sync + 'static>;

#[derive(Clone)]
struct ReactiveFactories {
    key: KeyFactoryFn,
    audio: AudioFactoryFn,
    screen: ScreenFactoryFn,
}

impl ReactiveFactories {
    fn production() -> Self {
        let feed = Arc::clone(crate::tray_host::shared_key_press_feed());
        Self {
            key: Arc::new(move || PreySenseKeyPressSource::lazy_factory(Some(Arc::clone(&feed)))()),
            audio: Arc::new(|| {
                let mut audio = LoopbackSpectrum::new_inactive();
                audio.start()?;
                Ok(Box::new(audio))
            }),
            screen: Arc::new(|| {
                #[cfg(windows)]
                {
                    WindowsScreenCapture::open().map(|c| Box::new(c) as Box<dyn ScreenCapture>)
                }
                #[cfg(not(windows))]
                {
                    Err("Screen mirror capture requires Windows DXGI.".into())
                }
            }),
        }
    }
}

impl std::fmt::Debug for ReactiveFactories {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReactiveFactories").finish_non_exhaustive()
    }
}

type KeyboardFrame = [LightingRgb; FRAME_CELL_COUNT];

#[derive(Debug)]
struct ContinuousRunner {
    // Runner ownership keeps completed frames from a previous effect out of a new session.
    preview: Arc<Mutex<Option<KeyboardFrame>>>,
    stop: Arc<AtomicBool>,
    // Cleared under the `Status` lock as the thread exits, so a plan revision bumped
    // while this is set is always observed by the thread.
    live: Arc<AtomicBool>,
    // Weak so the runner stored inside `Status` does not form a reference cycle.
    status: std::sync::Weak<Mutex<Status>>,
    wake: Arc<RunnerWake>,
    done_rx: mpsc::Receiver<()>,
    _join: Option<JoinHandle<()>>,
}

impl ContinuousRunner {
    /// Caller must hold the `Status` mutex.
    fn is_live(&self) -> bool {
        self.live.load(Ordering::Acquire)
    }

    /// Caller must hold the `Status` mutex so the waiter cannot miss the wakeup.
    fn request_stop_locked(&self) {
        self.stop.store(true, Ordering::Release);
        self.wake.notify_all();
    }

    fn wait_stopped(&self, timeout: Duration) -> bool {
        if let Some(status) = self.status.upgrade() {
            let _guard = status.lock().unwrap_or_else(|e| e.into_inner());
            self.request_stop_locked();
        } else {
            self.request_stop_locked();
        }
        matches!(
            self.done_rx.recv_timeout(timeout),
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected)
        )
    }
}

#[derive(Debug, Clone)]
enum ContinuousSpec {
    SoftwareEffect {
        effect_id: String,
        settings: Box<DeviceLightingConfig>,
        overlay_effect_id: Option<String>,
    },
    CustomAnimation {
        name: String,
        frames: Vec<ContinuousAnimFrame>,
        brightness: u8,
        music_sync: u8,
        overlay_effect_id: Option<String>,
    },
}

#[derive(Debug)]
struct RunnerWake {
    idle: Condvar,
    frame: Option<FrameWake>,
}

impl RunnerWake {
    fn notify_all(&self) {
        self.idle.notify_all();
        if let Some(frame) = &self.frame {
            frame.notify();
        }
    }
}

/// Fractional frame period for a target FPS in `1..=60`, rounded to the nearest
/// nanosecond so rates such as 60/30/24/15 FPS do not drift from ms truncation.
fn frame_period_for(fps: u32) -> Duration {
    let clamped = u64::from(fps.clamp(1, 60));
    Duration::from_nanos((1_000_000_000u64 + clamped / 2) / clamped)
}

/// Rolling-deadline frame pacer with bounded stall handling and zero spinning.
///
/// Late wakes pull back toward the rolling schedule instead of shifting every
/// subsequent deadline forward. Once behind by at least one full period, missed
/// slots are dropped and the next deadline is re-anchored one period ahead of
/// `now` so stalls (e.g. sleep/resume or preemption) cannot cause catch-up bursts.
#[derive(Debug, Clone, Copy)]
struct FramePacer {
    period: Duration,
    last_frame: Instant,
    next_deadline: Instant,
}

impl FramePacer {
    fn new(period: Duration, now: Instant) -> Self {
        let period = period.max(Duration::from_millis(1));
        Self {
            period,
            last_frame: now,
            next_deadline: now + period,
        }
    }

    fn set_period(&mut self, period: Duration, now: Instant) {
        let period = period.max(Duration::from_millis(1));
        self.period = period;
        // Pull a far-out deadline closer when switching to a faster sink without
        // resetting phase for an already-imminent frame.
        self.next_deadline = self.next_deadline.min(now + period);
    }

    fn reset(&mut self, now: Instant) {
        self.last_frame = now;
        self.next_deadline = now + self.period;
    }

    fn reset_immediate(&mut self, now: Instant) {
        self.last_frame = now;
        self.next_deadline = now;
    }

    fn remaining(&self, now: Instant) -> Duration {
        self.next_deadline.saturating_duration_since(now)
    }

    fn begin_frame(&mut self, now: Instant) -> f64 {
        let dt = now
            .saturating_duration_since(self.last_frame)
            .as_secs_f64()
            .clamp(0.001, 0.2);
        self.last_frame = now;
        let candidate = self.next_deadline + self.period;
        // Drop missed slots once behind by at least one full period so stalls
        // cannot trigger back-to-back catch-up bursts or busy-looping.
        self.next_deadline = if candidate <= now {
            now + self.period
        } else {
            candidate
        };
        dt
    }
}

/// `spec` is the keyboard effect. Without one, the runner drives only independent
/// secondary effects and leaves keyboard and synced sinks to firmware writes.
fn spawn_continuous_runner(
    sinks: Vec<Box<dyn LightingTransportSink>>,
    spec: Option<ContinuousSpec>,
    status: Arc<Mutex<Status>>,
    wake: Arc<RunnerWake>,
    factories: ReactiveFactories,
) -> Option<ContinuousRunner> {
    if sinks.is_empty() {
        status.lock().unwrap_or_else(|e| e.into_inner()).error =
            Some("No lighting devices available for continuous playback.".into());
        return None;
    }
    let keyboard_driven = spec.is_some();
    let (
        discovered,
        initial_plan,
        initial_plan_rev,
        initial_overlay_rev,
        initial_audio_rev,
        initial_overlay_colors,
        initial_overlay_auto,
        live_brightness,
    ) = {
        let mut state = status.lock().unwrap_or_else(|e| e.into_inner());
        let bri = Arc::new(AtomicU8::new(0));
        state.continuous_brightness = Some(Arc::clone(&bri));
        (
            state.discovered.clone(),
            state.sink_plan.clone(),
            state.sink_plan_revision,
            state.overlay_revision,
            state.audio_revision,
            state.typing_overlay_colors_hex.clone(),
            state.typing_overlay_auto_color,
            bri,
        )
    };
    let zone_count = resolve_keyboard_zone_count(&sinks, discovered.as_deref());
    let (effect, settings, brightness, overlay_effect_id) = match spec {
        None => (
            Box::new(preysense_lighting::effects::StaticEffect) as Box<dyn Effect>,
            EffectSettings {
                zone_count: zone_count.clamp(1, 16),
                ..EffectSettings::default()
            },
            100,
            None,
        ),
        Some(ContinuousSpec::SoftwareEffect {
            effect_id,
            settings,
            overlay_effect_id,
        }) => {
            let Some(fx) = EffectRegistry::create(&effect_id) else {
                status.lock().unwrap_or_else(|e| e.into_inner()).error =
                    Some(format!("Unknown lighting effect '{effect_id}'."));
                return None;
            };
            let eff_settings = parse_effect_settings(&settings, zone_count);
            let bri = settings.brightness.min(100) as u8;
            (fx, eff_settings, bri, overlay_effect_id)
        }
        Some(ContinuousSpec::CustomAnimation {
            name,
            frames,
            brightness,
            music_sync,
            overlay_effect_id,
        }) => {
            let Some(fx) = CustomAnimationEffect::new(name, frames, music_sync) else {
                status.lock().unwrap_or_else(|e| e.into_inner()).error =
                    Some("Custom animation contains no playable frames.".into());
                return None;
            };
            let eff_settings = EffectSettings {
                zone_count: zone_count.clamp(1, 16),
                ..EffectSettings::default()
            };
            (
                Box::new(fx) as Box<dyn Effect>,
                eff_settings,
                brightness.min(100),
                overlay_effect_id,
            )
        }
    };

    let keyboard = sinks
        .iter()
        .find(|s| {
            matches!(
                s.kind(),
                LightingSinkKind::PerKeyKeyboard | LightingSinkKind::ZoneKeyboard
            )
        })
        .map(|s| (s.device_id().to_owned(), s.led_count()));
    let preview = Arc::new(Mutex::new(None));
    let latest = Arc::clone(&preview);
    let publish = move |engine: &UnifiedLightingEngine| {
        let Some((id, count)) = keyboard.as_ref() else {
            return;
        };
        let Some((cells, brightness)) = engine.delivered_frame(id) else {
            return;
        };
        let mut frame = *cells;
        if brightness == 0 {
            frame.fill(RGB_BLACK);
        } else if matches!(*count, 3 | 4) {
            use preysense_lighting::layouts::ZoneLayout;
            let mut zones = [RGB_BLACK; 4];
            ZoneLayout::average_into(cells, *count, &mut zones[..*count]);
            ZoneLayout::spread(&zones[..*count], &mut frame, *count);
        }
        *latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame);
    };
    live_brightness.store(brightness.min(100), Ordering::Release);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop);
    let live = Arc::new(AtomicBool::new(true));
    let live_worker = Arc::clone(&live);
    let wake_worker = Arc::clone(&wake);
    let status_weak = Arc::downgrade(&status);
    let (done_tx, done_rx) = mpsc::channel();
    let planned: Vec<PlannedSink> = sinks.iter().map(|s| PlannedSink::of(s.as_ref())).collect();
    // Per-sink rate limiting lives inside UnifiedLightingEngine, so drive the engine at
    // the fastest driven sink's rate (capped to 60 FPS) instead of dragging per-key
    // keyboards down to a 10 FPS EC lightbar.
    let apply_plan = move |engine: &mut UnifiedLightingEngine,
                           plan: &SecondarySinkPlan,
                           discovered: Option<&[LightingDeviceInfo]>|
          -> u32 {
        let mut fps = 0u32;
        for info in &planned {
            let reuse = engine.take_sink_software_effect(&info.id);
            let config = plan_sink_config(info, keyboard_driven, plan, discovered, reuse);
            if config.base.sync_mode != LightingSinkSyncMode::External {
                fps = fps.max(info.max_fps);
            }
            engine.set_sink_config(&info.id, config);
        }
        fps
    };

    let join = std::thread::Builder::new()
        .name("preysense-lighting-anim".into())
        .spawn(move || {
            let mut engine = UnifiedLightingEngine::new();
            for sink in sinks {
                let parked = EngineSinkConfig {
                    base: LightingSinkConfig {
                        sync_mode: LightingSinkSyncMode::External,
                        ..LightingSinkConfig::default()
                    },
                    ..EngineSinkConfig::default()
                };
                engine.add_sink(sink, parked);
            }
            let target_fps = apply_plan(&mut engine, &initial_plan, discovered.as_deref());
            if target_fps > 0 {
                let target_fps = target_fps.clamp(1, 60);
                let mut timer = FrameTimer::new();
                let mut pacer = FramePacer::new(frame_period_for(target_fps), Instant::now());
                engine.set_target_fps(target_fps);
                engine.set_brightness_percent(brightness);
                engine.update_settings(|s| *s = settings);
                if let Some(ov_id) = overlay_effect_id.as_deref()
                    && let Some(ov_fx) = resolve_overlay_effect(Some(ov_id))
                {
                    let ov_settings = build_overlay_settings(
                        engine.settings(),
                        ov_id,
                        resolve_overlay_colors(&initial_overlay_colors),
                        initial_overlay_auto,
                    );
                    engine.update_overlay_settings(|s| *s = ov_settings);
                    engine.set_overlay(Some(ov_fx));
                }
                engine.set_effect(effect);
                // Install lazy on-demand reactive inputs only after sinks/effect/overlay are
                // configured so hook / WASAPI loopback / DXGI duplication allocate strictly on demand.
                let key_factory = Arc::clone(&factories.key);
                let screen_factory = Arc::clone(&factories.screen);
                let make_audio_factory = |st: Arc<Mutex<Status>>, af: AudioFactoryFn| {
                    move || {
                        if st
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .demo_audio_enabled
                        {
                            Ok(Box::new(DemoAudio::new()) as Box<dyn AudioSpectrum>)
                        } else {
                            af()
                        }
                    }
                };
                engine.set_key_source_factory(move || key_factory());
                engine.set_audio_factory(make_audio_factory(
                    Arc::clone(&status),
                    Arc::clone(&factories.audio),
                ));
                engine.set_screen_capture_factory(move || screen_factory());
                let mut display_off = status.lock().unwrap_or_else(|e| e.into_inner()).display_off;
                engine.set_display_off(display_off);
                engine.start();
                if let Some(err) = engine.take_last_error() {
                    status.lock().unwrap_or_else(|e| e.into_inner()).error = Some(err);
                }
                let mut applied_overlay_rev = initial_overlay_rev;
                let mut applied_audio_rev = initial_audio_rev;
                let mut applied_brightness = brightness.min(100);
                pacer.reset(Instant::now());
                let mut applied_plan_rev = initial_plan_rev;
                let mut outcome = engine.step_once(0.0);
                pacer.set_period(
                    frame_period_for(engine.effective_render_fps().clamp(1, 60)),
                    Instant::now(),
                );
                publish(&engine);
                if let Some(err) = engine.take_last_error() {
                    status.lock().unwrap_or_else(|e| e.into_inner()).error = Some(err);
                }
                while !stop_worker.load(Ordering::Acquire) {
                    let (dimmed, next_overlay, audio_changed, off, next_plan) = {
                        let state = status.lock().unwrap_or_else(|e| e.into_inner());
                        if !outcome.has_continuous_work
                            && state.sink_plan_revision == applied_plan_rev
                        {
                            if let Some(retry_at) = outcome.min_next_retry_at {
                                let delay = Duration::from_secs_f64(
                                    (retry_at - engine.clock_seconds()).clamp(0.001, 0.25),
                                );
                                let started = Instant::now();
                                let (guard, _) = wake_worker
                                    .idle
                                    .wait_timeout_while(state, delay, |s| {
                                        !stop_worker.load(Ordering::Acquire)
                                            && s.sink_plan_revision == applied_plan_rev
                                    })
                                    .unwrap_or_else(|e| e.into_inner());
                                let changed = guard.sink_plan_revision != applied_plan_rev;
                                drop(guard);
                                if !changed && !stop_worker.load(Ordering::Acquire) {
                                    outcome = engine.step_once(started.elapsed().as_secs_f64());
                                    if outcome.frames_sent > 0 {
                                        publish(&engine);
                                    }
                                    if let Some(err) = engine.take_last_error() {
                                        status
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .error = Some(err);
                                    }
                                }
                                continue;
                            }
                            // Cleared under the lock so a concurrent plan bump either
                            // lands before this check or sees the runner as exited.
                            live_worker.store(false, Ordering::Release);
                            break;
                        }
                        let plan = (state.sink_plan_revision != applied_plan_rev)
                            .then(|| (state.sink_plan_revision, state.sink_plan.clone()));
                        let ov = if state.overlay_revision != applied_overlay_rev {
                            Some((
                                state.overlay_revision,
                                state.typing_overlay_id.clone(),
                                state.typing_overlay_colors_hex.clone(),
                                state.typing_overlay_auto_color,
                            ))
                        } else {
                            None
                        };
                        let ac = if state.audio_revision != applied_audio_rev {
                            Some(state.audio_revision)
                        } else {
                            None
                        };
                        (state.software_idle_dimmed, ov, ac, state.display_off, plan)
                    };
                    if let Some((rev, plan)) = next_plan {
                        applied_plan_rev = rev;
                        let fps = apply_plan(&mut engine, &plan, discovered.as_deref());
                        let fps = fps.clamp(1, 60);
                        engine.set_target_fps(fps);
                        pacer.set_period(
                            frame_period_for(engine.effective_render_fps().clamp(1, 60)),
                            Instant::now(),
                        );
                        // Re-evaluate exit with the new plan instead of a stale outcome.
                        outcome.has_continuous_work = true;
                    }
                    if display_off != off {
                        display_off = off;
                        engine.set_display_off(off);
                    }
                    if let Some(rev) = audio_changed {
                        applied_audio_rev = rev;
                        engine.set_audio_factory(make_audio_factory(
                            Arc::clone(&status),
                            Arc::clone(&factories.audio),
                        ));
                        if let Some(err) = engine.take_last_error() {
                            status.lock().unwrap_or_else(|e| e.into_inner()).error = Some(err);
                        }
                    }
                    let next_bri = live_brightness.load(Ordering::Acquire).min(100);
                    if next_bri != applied_brightness {
                        applied_brightness = next_bri;
                        engine.set_brightness_percent(next_bri);
                    }
                    if let Some((rev, ov_id, ov_colors, ov_auto)) = next_overlay {
                        applied_overlay_rev = rev;
                        // Typing overlays belong to the keyboard effect only.
                        if keyboard_driven
                            && let Some(id) = ov_id.as_deref()
                            && let Some(ov_fx) = resolve_overlay_effect(Some(id))
                        {
                            let ov_settings = build_overlay_settings(
                                engine.settings(),
                                id,
                                resolve_overlay_colors(&ov_colors),
                                ov_auto,
                            );
                            engine.update_overlay_settings(|s| *s = ov_settings);
                            engine.set_overlay(Some(ov_fx));
                        } else {
                            engine.set_overlay(None);
                        }
                        if let Some(err) = engine.take_last_error() {
                            status.lock().unwrap_or_else(|e| e.into_inner()).error = Some(err);
                        }
                    }
                    if dimmed {
                        if !engine.is_idle_dimmed() {
                            engine.set_idle_dimmed(true);
                            let mut outcome = engine.step_once(0.0);
                            publish(&engine);
                            // Finish delivering the off frame before parking indefinitely.
                            while let Some(retry_at) = outcome.min_next_retry_at {
                                let delay = Duration::from_secs_f64(
                                    (retry_at - engine.clock_seconds()).clamp(0.001, 5.0),
                                );
                                let started = Instant::now();
                                let guard = status.lock().unwrap_or_else(|e| e.into_inner());
                                let (guard, _) = wake_worker
                                    .idle
                                    .wait_timeout_while(guard, delay, |s| {
                                        s.software_idle_dimmed
                                            && !stop_worker.load(Ordering::Acquire)
                                    })
                                    .unwrap_or_else(|e| e.into_inner());
                                if !guard.software_idle_dimmed
                                    || stop_worker.load(Ordering::Acquire)
                                {
                                    break;
                                }
                                drop(guard);
                                outcome = engine.step_once(started.elapsed().as_secs_f64());
                                if outcome.frames_sent > 0 {
                                    publish(&engine);
                                }
                                if let Some(err) = engine.take_last_error() {
                                    status.lock().unwrap_or_else(|e| e.into_inner()).error =
                                        Some(err);
                                }
                            }
                        }
                        let guard = status.lock().unwrap_or_else(|e| e.into_inner());
                        drop(wake_worker.idle.wait_while(guard, |s| {
                            s.software_idle_dimmed && !stop_worker.load(Ordering::Acquire)
                        }));
                        continue;
                    }
                    if engine.is_idle_dimmed() {
                        engine.set_idle_dimmed(false);
                        pacer.reset_immediate(Instant::now());
                    }
                    let mut now = Instant::now();
                    let effective_period =
                        frame_period_for(engine.effective_render_fps().clamp(1, 60));
                    if effective_period != pacer.period {
                        pacer.set_period(effective_period, now);
                    }
                    let sleep_for = pacer.remaining(now);
                    if !sleep_for.is_zero() {
                        let unchanged = |s: &mut Status| {
                            !stop_worker.load(Ordering::Acquire)
                                && !s.software_idle_dimmed
                                && s.display_off == display_off
                                && s.overlay_revision == applied_overlay_rev
                                && s.audio_revision == applied_audio_rev
                                && s.sink_plan_revision == applied_plan_rev
                                && live_brightness.load(Ordering::Acquire).min(100)
                                    == applied_brightness
                        };
                        let mut guard = status.lock().unwrap_or_else(|e| e.into_inner());
                        if !unchanged(&mut guard) {
                            continue;
                        }
                        if let (Some(clock), Some(wake)) = (&timer, &wake_worker.frame) {
                            drop(guard);
                            match wake.wait_until(clock, pacer.next_deadline) {
                                FrameWait::Due => {}
                                FrameWait::Interrupted => continue,
                                FrameWait::Failed => {
                                    timer = None;
                                    continue;
                                }
                            }
                        } else {
                            let (_guard, result) = wake_worker
                                .idle
                                .wait_timeout_while(guard, sleep_for, unchanged)
                                .unwrap_or_else(|e| e.into_inner());
                            if !result.timed_out() {
                                continue;
                            }
                        }
                        if stop_worker.load(Ordering::Acquire) {
                            break;
                        }
                        now = Instant::now();
                        if !pacer.remaining(now).is_zero() {
                            continue;
                        }
                    }
                    let dt = pacer.begin_frame(now);
                    outcome = engine.step_once(dt);
                    if outcome.frames_sent > 0 {
                        publish(&engine);
                    }
                    if let Some(err) = engine.take_last_error() {
                        status.lock().unwrap_or_else(|e| e.into_inner()).error = Some(err);
                    }
                }
                engine.stop();
            } else {
                status.lock().unwrap_or_else(|e| e.into_inner()).error =
                    Some("No lighting sinks available for continuous playback.".into());
            }
            let (pending_cmd, worker_weak) = {
                let mut state = status.lock().unwrap_or_else(|e| e.into_inner());
                live_worker.store(false, Ordering::Release);
                let is_current = state
                    .continuous_runner
                    .as_ref()
                    .is_some_and(|r| Arc::ptr_eq(&r.stop, &stop_worker));
                let pending = if is_current {
                    state.continuous_effect_active = false;
                    state.pending_after_runner_stop.take()
                } else {
                    None
                };
                let weak = if pending.is_some() {
                    state.worker_ref.clone()
                } else {
                    None
                };
                if is_current {
                    state.notify_ui();
                }
                (pending, weak)
            };
            let _ = done_tx.send(());
            if let Some(cmd) = pending_cmd
                && let Some(worker) = worker_weak.and_then(|w| w.upgrade())
            {
                let _ = worker.submit(Batch {
                    _owner: Arc::clone(&worker),
                    commands: vec![cmd],
                });
            }
        })
        .ok()?;

    Some(ContinuousRunner {
        preview,
        stop,
        live,
        status: status_weak,
        wake,
        done_rx,
        _join: Some(join),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum LightingHostCommand {
    ApplyDevice {
        device_id: String,
        settings: Box<DeviceLightingConfig>,
    },
    ApplyOff {
        device_id: String,
    },
    DiscoverDevices,
    ReassertResume,
    RefreshBrightness {
        device_id: String,
    },
    SetBacklightTimeout {
        brightness: u8,
        timeout_seconds: u16,
    },
    RefreshBacklightStatus,
    SetIdleTimeoutSeconds(u32),
    SetSoftwareIdleDimmed(bool),
    StartSoftwareEffect {
        effect_id: String,
        settings: Box<DeviceLightingConfig>,
        overlay_effect_id: Option<String>,
    },
    StartCustomAnimation {
        name: String,
        frames: Vec<ContinuousAnimFrame>,
        brightness: u8,
        music_sync: u8,
        overlay_effect_id: Option<String>,
    },
    SetTypingOverlay(Option<String>),
    SetTypingOverlayStyle {
        color_hex: String,
        secondary_color_hex: String,
        third_color_hex: String,
        fourth_color_hex: String,
        auto_color: bool,
    },
    SetDemoAudio(bool),
    SetContinuousBrightness(u8),
    StopContinuousEffect,
}

impl LightingHostCommand {
    // Resume invalidates cached enablement before discovery/writes. Readback runs last.
    fn slot(&self) -> (u8, &str) {
        match self {
            Self::ReassertResume => (0, ""),
            Self::DiscoverDevices => (0, "discover"),
            Self::SetIdleTimeoutSeconds(_) => (0, "idle_timeout"),
            Self::SetSoftwareIdleDimmed(_) => (0, "idle_timeout_dim"),
            Self::SetDemoAudio(_) => (0, "demo_audio"),
            Self::ApplyDevice { device_id, .. } | Self::ApplyOff { device_id } => (1, device_id),
            Self::SetTypingOverlayStyle { .. } => (1, "typing_overlay_style"),
            Self::StartSoftwareEffect { .. }
            | Self::StartCustomAnimation { .. }
            | Self::StopContinuousEffect => (2, "continuous_effect"),
            Self::SetTypingOverlay(_) => (3, "typing_overlay"),
            Self::SetContinuousBrightness(_) => (3, "continuous_brightness"),
            Self::RefreshBrightness { device_id } => (4, device_id),
            Self::SetBacklightTimeout { .. } => (5, "backlight_timeout"),
            Self::RefreshBacklightStatus => (6, "backlight_status"),
        }
    }
}

/// Injectable adapter over Acer EC HID feature report `0xA0` (`1025174B` / `0xFF05`).
pub trait EcBacklightBackend: Send + Sync + 'static {
    fn try_set(&self, brightness: u8, timeout_seconds: u16) -> bool;
    fn try_get(&self) -> Option<EcBacklightStatus>;
}

/// Strictly lazy production adapter: opens no HID handles until first command.
struct LazyEcBacklight {
    inner: OnceLock<AcerEcHidBacklight>,
}

impl LazyEcBacklight {
    const fn new() -> Self {
        Self {
            inner: OnceLock::new(),
        }
    }

    fn get(&self) -> &AcerEcHidBacklight {
        self.inner
            .get_or_init(|| AcerEcHidBacklight::new(Arc::new(Win32HidTransportOpener), None))
    }
}

impl EcBacklightBackend for LazyEcBacklight {
    fn try_set(&self, brightness: u8, timeout_seconds: u16) -> bool {
        self.get()
            .try_set(i32::from(brightness.min(100)), i32::from(timeout_seconds))
    }

    fn try_get(&self) -> Option<EcBacklightStatus> {
        self.get().try_get()
    }
}

pub trait LightingBackend: Send + Sync + 'static {
    /// Only brightness reads return a value.
    fn execute(
        &self,
        command: &LightingHostCommand,
        cancel: &CancellationToken,
    ) -> Result<Option<u8>, String>;

    /// Passive read-only device discovery; never writes hardware lighting state.
    fn discover_devices(
        &self,
        _cancel: &CancellationToken,
    ) -> Result<Vec<LightingDeviceInfo>, String> {
        Ok(Vec::new())
    }

    /// Creates reusable hardware transport sinks for continuous software effects / animations.
    fn create_continuous_sinks(&self) -> Result<Vec<Box<dyn LightingTransportSink>>, String> {
        Ok(Vec::new())
    }
}

/// Resolves a logical config key (`keyboard`, `light_bar`, `cover`, `turbo_key`)
/// or an exact discovered device ID against the live device list.
pub fn resolve_target_device_id<'a>(
    device_id: &'a str,
    devices: &'a [LightingDeviceInfo],
) -> Option<&'a str> {
    if let Some(exact) = devices.iter().find(|d| d.id == device_id) {
        return Some(exact.id.as_str());
    }
    match device_id {
        "keyboard" => devices
            .iter()
            .find(|d| d.kind.eq_ignore_ascii_case("Keyboard"))
            .map(|d| d.id.as_str()),
        "light_bar" => devices
            .iter()
            .find(|d| d.is_light_bar())
            .map(|d| d.id.as_str()),
        "cover" => devices
            .iter()
            .find(|d| d.is_cover_logo() || d.is_base_logo())
            .map(|d| d.id.as_str()),
        "turbo_key" => devices
            .iter()
            .find(|d| d.is_mode_key())
            .map(|d| d.id.as_str()),
        _ => None,
    }
}

impl LightingBackend for OemLightingController {
    fn execute(
        &self,
        command: &LightingHostCommand,
        cancel: &CancellationToken,
    ) -> Result<Option<u8>, String> {
        let (device_id, settings) = match command {
            LightingHostCommand::ReassertResume => {
                self.reassert_platform_enablement();
                return Ok(None);
            }
            LightingHostCommand::DiscoverDevices => {
                self.discover_devices(cancel)?;
                return Ok(None);
            }
            LightingHostCommand::RefreshBrightness { device_id } => {
                let devices = self.discover(false).map_err(|e| e.to_string())?;
                let resolved =
                    resolve_target_device_id(device_id, &devices).unwrap_or(device_id.as_str());
                return self
                    .try_get_device_brightness(resolved)
                    .map(Some)
                    .ok_or_else(|| "Lighting brightness unavailable".to_owned());
            }
            LightingHostCommand::ApplyDevice {
                device_id,
                settings,
            } => (device_id, settings.as_ref()),
            LightingHostCommand::ApplyOff { device_id } => (
                device_id,
                &DeviceLightingConfig {
                    enabled: false,
                    ..Default::default()
                },
            ),
            LightingHostCommand::SetBacklightTimeout { .. }
            | LightingHostCommand::RefreshBacklightStatus
            | LightingHostCommand::SetIdleTimeoutSeconds(_)
            | LightingHostCommand::SetSoftwareIdleDimmed(_)
            | LightingHostCommand::StartSoftwareEffect { .. }
            | LightingHostCommand::StartCustomAnimation { .. }
            | LightingHostCommand::SetTypingOverlay(_)
            | LightingHostCommand::SetTypingOverlayStyle { .. }
            | LightingHostCommand::SetDemoAudio(_)
            | LightingHostCommand::SetContinuousBrightness(_)
            | LightingHostCommand::StopContinuousEffect => return Ok(None),
        };
        let devices = self.discover(false).map_err(|e| e.to_string())?;
        let resolved = resolve_target_device_id(device_id, &devices)
            .ok_or_else(|| format!("Lighting device '{device_id}' is not available."))?;
        if !cancel.is_cancelled() {
            self.apply(resolved, settings).map_err(|e| e.to_string())?;
        }
        Ok(None)
    }

    fn discover_devices(
        &self,
        _cancel: &CancellationToken,
    ) -> Result<Vec<LightingDeviceInfo>, String> {
        // A transiently unavailable WMI provider can leave an empty cached snapshot.
        // Retry only that case so a live controller retains its sinks and ownership.
        let retry = self.discovery_state() == LightingDiscoveryState::Unsupported;
        self.discover(retry).map_err(|e| e.to_string())
    }

    fn create_continuous_sinks(&self) -> Result<Vec<Box<dyn LightingTransportSink>>, String> {
        self.create_lighting_sinks(None, None)
            .map_err(|e| e.to_string())
    }
}

#[derive(Debug, Default)]
struct Status {
    started_ms: Option<u64>,
    error: Option<String>,
    brightness: BTreeMap<String, u8>,
    discovered: Option<Vec<LightingDeviceInfo>>,
    discovered_revision: u64,
    configured_backlight_timeout_seconds: Option<u16>,
    backlight_status: Option<EcBacklightStatus>,
    continuous_effect_active: bool,
    continuous_runner: Option<ContinuousRunner>,
    pending_after_runner_stop: Option<LightingHostCommand>,
    worker_ref: Option<std::sync::Weak<LatestBackgroundWorker<Batch>>>,
    // Keyboard effect owned by the runner; independent secondary effects can run without one.
    keyboard_spec: Option<ContinuousSpec>,
    sink_plan: SecondarySinkPlan,
    sink_plan_revision: u64,
    typing_overlay_id: Option<String>,
    typing_overlay_colors_hex: [Option<String>; 4],
    typing_overlay_auto_color: Option<bool>,
    overlay_revision: u64,
    demo_audio_enabled: bool,
    audio_revision: u64,
    continuous_brightness: Option<Arc<AtomicU8>>,
    idle_timeout_seconds: u32,
    software_idle_dimmed: bool,
    display_off: bool,
    ui_wake_hwnd: isize,
}

impl Status {
    fn notify_ui(&self) {
        crate::tray_host::post_tray_wake(self.ui_wake_hwnd);
    }

    fn runner_live(&self) -> bool {
        self.continuous_runner
            .as_ref()
            .is_some_and(ContinuousRunner::is_live)
    }

    /// Drops every plan entry naming this secondary (concrete id, logical key, or the
    /// logical key's resolved id). Returns whether it was synced / independent.
    fn take_secondary_plan(&mut self, device_id: &str) -> (bool, bool) {
        let discovered = self.discovered.as_deref();
        let mut keys = vec![device_id.to_owned()];
        if let Some(key) = logical_key_for_device_id(device_id, discovered) {
            keys.push(key.to_owned());
            if let Some(resolved) = discovered.and_then(|d| resolve_target_device_id(key, d)) {
                keys.push(resolved.to_owned());
            }
        }
        let mut was_synced = false;
        let mut was_independent = false;
        for key in &keys {
            was_synced |= self.sink_plan.synced.remove(key);
            was_independent |= self.sink_plan.independent.remove(key).is_some();
        }
        (was_synced, was_independent)
    }

    fn bump_sink_plan(&mut self) {
        self.sink_plan_revision = self.sink_plan_revision.wrapping_add(1);
        if let Some(runner) = self.continuous_runner.as_ref() {
            runner.wake.notify_all();
        }
    }
}

/// Replaces the continuous runner with one driving the keyboard effect (when
/// `with_keyboard`) plus every planned independent secondary effect. Returns false
/// when the previous runner is still stopping.
fn restart_runner(
    working: &Arc<Mutex<Status>>,
    wake: &Arc<RunnerWake>,
    backend: &dyn LightingBackend,
    factories: &ReactiveFactories,
    with_keyboard: bool,
    stopping_error: &str,
    pending_cmd: Option<&LightingHostCommand>,
) -> bool {
    let prev = working
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .continuous_runner
        .take();
    if let Some(runner) = prev
        && !runner.wait_stopped(Duration::from_millis(250))
    {
        let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
        state.continuous_runner = Some(runner);
        if let Some(cmd) = pending_cmd {
            state.pending_after_runner_stop = Some(cmd.clone());
        }
        state.error = Some(stopping_error.into());
        return false;
    }
    let spec = {
        let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cmd) = pending_cmd
            && state
                .pending_after_runner_stop
                .as_ref()
                .is_some_and(|p| p.slot() == cmd.slot())
        {
            state.pending_after_runner_stop = None;
        }
        let spec = if with_keyboard {
            state.keyboard_spec.clone()
        } else {
            None
        };
        if spec.is_none() && state.sink_plan.independent.is_empty() {
            state.continuous_effect_active = false;
            state.notify_ui();
            return true;
        }
        spec
    };
    let keyboard = spec.is_some();
    match backend.create_continuous_sinks() {
        Ok(sinks) => {
            let runner = spawn_continuous_runner(
                sinks,
                spec,
                Arc::clone(working),
                Arc::clone(wake),
                factories.clone(),
            );
            let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
            // A runner that already exited cleared nothing because it was not stored yet.
            state.continuous_effect_active =
                keyboard && runner.as_ref().is_some_and(ContinuousRunner::is_live);
            if keyboard && runner.is_none() {
                state.keyboard_spec = None;
            }
            state.continuous_runner = runner;
            state.notify_ui();
        }
        Err(err) => {
            let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
            state.continuous_effect_active = false;
            if keyboard {
                state.keyboard_spec = None;
            }
            state.error = Some(err);
            state.notify_ui();
        }
    }
    true
}

struct Batch {
    // LatestBackgroundWorker joins on drop. Keep it alive through execution so
    // a wedged driver cannot force the UI to perform that join. Cancellation
    // clears pending batches. The active batch releases its owner on the worker
    // itself, where LatestBackgroundWorker explicitly skips self-join.
    _owner: Arc<LatestBackgroundWorker<Batch>>,
    commands: Vec<LightingHostCommand>,
}

impl Batch {
    fn merge(mut self, next: Self) -> Self {
        for command in next.commands {
            if matches!(
                command,
                LightingHostCommand::StartSoftwareEffect { .. }
                    | LightingHostCommand::StartCustomAnimation { .. }
            ) {
                // Newer Start* carries the authoritative overlay; discard stale queued SetTypingOverlay.
                self.commands
                    .retain(|c| !matches!(c, LightingHostCommand::SetTypingOverlay(_)));
            }
            match self
                .commands
                .binary_search_by_key(&command.slot(), LightingHostCommand::slot)
            {
                Ok(i) => self.commands[i] = command,
                Err(i) => self.commands.insert(i, command),
            }
        }
        self
    }
}

#[derive(Debug)]
pub struct LightingHost {
    worker: Arc<LatestBackgroundWorker<Batch>>,
    status: Arc<Mutex<Status>>,
}

impl LightingHost {
    pub fn new(backend: Arc<dyn LightingBackend>) -> Self {
        Self::with_backlight_backend(backend, Arc::new(LazyEcBacklight::new()))
    }

    pub fn with_backlight_backend(
        backend: Arc<dyn LightingBackend>,
        backlight: Arc<dyn EcBacklightBackend>,
    ) -> Self {
        Self::with_backends_and_factories(backend, backlight, ReactiveFactories::production())
    }

    fn with_backends_and_factories(
        backend: Arc<dyn LightingBackend>,
        backlight: Arc<dyn EcBacklightBackend>,
        factories: ReactiveFactories,
    ) -> Self {
        let status = Arc::new(Mutex::new(Status::default()));
        let working = status.clone();
        let wake = Arc::new(RunnerWake {
            idle: Condvar::new(),
            frame: FrameWake::new(),
        });
        let wake_worker = Arc::clone(&wake);
        let worker = LatestBackgroundWorker::with_cancel(
            move |batch: Batch, cancel| {
                // Secondary writes sort before keyboard commands in a batch, so decide
                // keyboard ownership after the whole batch before skipping or writing them.
                let (keyboard_start_pending, keyboard_release_pending) = {
                    let discovered = working
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .discovered
                        .clone();
                    let start = batch.commands.iter().any(|c| {
                        matches!(
                            c,
                            LightingHostCommand::StartSoftwareEffect { .. }
                                | LightingHostCommand::StartCustomAnimation { .. }
                        )
                    });
                    let release = batch.commands.iter().any(|c| match c {
                        LightingHostCommand::StopContinuousEffect
                        | LightingHostCommand::ReassertResume => true,
                        LightingHostCommand::ApplyDevice { device_id, .. }
                        | LightingHostCommand::ApplyOff { device_id } => {
                            is_keyboard_device_id(device_id, discovered.as_deref())
                        }
                        _ => false,
                    });
                    (start, release)
                };
                for command in batch.commands {
                    if cancel.is_cancelled() {
                        break;
                    }
                    working.lock().unwrap_or_else(|e| e.into_inner()).started_ms =
                        Some(Win32InputClock.tick_count_ms());
                    match &command {
                        LightingHostCommand::StopContinuousEffect => {
                            {
                                let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                                state.started_ms = None;
                                state.keyboard_spec = None;
                                state.continuous_effect_active = false;
                                state.notify_ui();
                            }
                            // Independent secondary effects keep running without the keyboard.
                            restart_runner(
                                &working,
                                &wake_worker,
                                backend.as_ref(),
                                &factories,
                                false,
                                "Previous lighting effect is still stopping.",
                                Some(&command),
                            );
                            continue;
                        }
                        LightingHostCommand::SetDemoAudio(enabled) => {
                            let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                            state.started_ms = None;
                            if state.demo_audio_enabled != *enabled {
                                state.demo_audio_enabled = *enabled;
                                state.audio_revision = state.audio_revision.wrapping_add(1);
                                wake_worker.notify_all();
                            }
                            continue;
                        }
                        LightingHostCommand::SetContinuousBrightness(brightness) => {
                            let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                            state.started_ms = None;
                            if let Some(bri) = state.continuous_brightness.as_ref() {
                                bri.store((*brightness).min(100), Ordering::Release);
                                wake_worker.notify_all();
                            }
                            continue;
                        }
                        LightingHostCommand::SetTypingOverlay(overlay_id) => {
                            let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                            state.started_ms = None;
                            state.typing_overlay_id = overlay_id
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToOwned::to_owned);
                            state.overlay_revision = state.overlay_revision.wrapping_add(1);
                            wake_worker.notify_all();
                            continue;
                        }
                        LightingHostCommand::SetTypingOverlayStyle {
                            color_hex,
                            secondary_color_hex,
                            third_color_hex,
                            fourth_color_hex,
                            auto_color,
                        } => {
                            let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                            state.started_ms = None;
                            state.typing_overlay_colors_hex = [
                                Some(color_hex.clone()),
                                Some(secondary_color_hex.clone()),
                                Some(third_color_hex.clone()),
                                Some(fourth_color_hex.clone()),
                            ];
                            state.typing_overlay_auto_color = Some(*auto_color);
                            state.overlay_revision = state.overlay_revision.wrapping_add(1);
                            wake_worker.notify_all();
                            continue;
                        }
                        LightingHostCommand::StartSoftwareEffect {
                            effect_id,
                            settings,
                            overlay_effect_id,
                        } => {
                            {
                                let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                                state.started_ms = None;
                                state.typing_overlay_id = overlay_effect_id
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(ToOwned::to_owned);
                                state.overlay_revision = state.overlay_revision.wrapping_add(1);
                                state.keyboard_spec = Some(ContinuousSpec::SoftwareEffect {
                                    effect_id: effect_id.clone(),
                                    settings: settings.clone(),
                                    overlay_effect_id: overlay_effect_id.clone(),
                                });
                            }
                            restart_runner(
                                &working,
                                &wake_worker,
                                backend.as_ref(),
                                &factories,
                                true,
                                "Previous lighting effect is still stopping.",
                                Some(&command),
                            );
                            continue;
                        }
                        LightingHostCommand::StartCustomAnimation {
                            name,
                            frames,
                            brightness,
                            music_sync,
                            overlay_effect_id,
                        } => {
                            {
                                let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                                state.started_ms = None;
                                state.typing_overlay_id = overlay_effect_id
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(ToOwned::to_owned);
                                state.overlay_revision = state.overlay_revision.wrapping_add(1);
                                state.keyboard_spec = Some(ContinuousSpec::CustomAnimation {
                                    name: name.clone(),
                                    frames: frames.clone(),
                                    brightness: *brightness,
                                    music_sync: *music_sync,
                                    overlay_effect_id: overlay_effect_id.clone(),
                                });
                            }
                            restart_runner(
                                &working,
                                &wake_worker,
                                backend.as_ref(),
                                &factories,
                                true,
                                "Previous lighting animation is still stopping.",
                                Some(&command),
                            );
                            continue;
                        }
                        LightingHostCommand::DiscoverDevices => {
                            let outcome = backend.discover_devices(cancel);
                            let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                            state.started_ms = None;
                            match outcome {
                                Ok(devices) => {
                                    state.discovered = Some(devices);
                                    state.discovered_revision =
                                        state.discovered_revision.wrapping_add(1);
                                }
                                Err(error) => {
                                    state.error = Some(error);
                                }
                            }
                            state.notify_ui();
                            continue;
                        }
                        LightingHostCommand::SetBacklightTimeout {
                            brightness,
                            timeout_seconds,
                        } => {
                            let ok = backlight.try_set(*brightness, *timeout_seconds);
                            let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                            state.started_ms = None;
                            state.configured_backlight_timeout_seconds = Some(*timeout_seconds);
                            if ok {
                                state.backlight_status = Some(EcBacklightStatus {
                                    enabled: true,
                                    brightness: u16::from((*brightness).min(100)),
                                    timeout_seconds: *timeout_seconds,
                                });
                            } else if state.error.is_none() {
                                // The optional HID timeout report must not mask an RGB write failure.
                                state.error = Some(
                                    "Keyboard backlight timeout was not acknowledged by EC.".into(),
                                );
                            }
                            continue;
                        }
                        LightingHostCommand::RefreshBacklightStatus => {
                            let read = backlight.try_get();
                            let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                            state.started_ms = None;
                            state.backlight_status = read;
                            continue;
                        }
                        LightingHostCommand::SetIdleTimeoutSeconds(secs) => {
                            let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                            state.started_ms = None;
                            state.idle_timeout_seconds = *secs;
                            if *secs == 0 {
                                state.software_idle_dimmed = false;
                                wake_worker.notify_all();
                            }
                            continue;
                        }
                        LightingHostCommand::SetSoftwareIdleDimmed(dimmed) => {
                            let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                            state.started_ms = None;
                            state.software_idle_dimmed = *dimmed && state.idle_timeout_seconds > 0;
                            wake_worker.notify_all();
                            continue;
                        }
                        _ => {}
                    }

                    // Secondary profiles the runner renders (synced while the keyboard runs a
                    // software effect, or an independent Dynamic Bar effect) never reach firmware;
                    // leaving runner ownership stops its frames before the firmware write.
                    let mut secondary_runner_change = None;
                    if let LightingHostCommand::ApplyDevice { device_id, .. }
                    | LightingHostCommand::ApplyOff { device_id } = &command
                    {
                        let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                        let discovered = state.discovered.clone();
                        if is_keyboard_device_id(device_id, discovered.as_deref()) {
                            if keyboard_start_pending {
                                // A StartSoftwareEffect / StartCustomAnimation later in this same
                                // batch immediately takes keyboard ownership; skip the stale write.
                                state.started_ms = None;
                                continue;
                            }
                        } else {
                            let (ownership, unresolved_sync) = match &command {
                                LightingHostCommand::ApplyDevice { settings, .. } => (
                                    secondary_ownership(device_id, settings, discovered.as_deref()),
                                    settings.mode == SECONDARY_MODE_SYNC_WITH_KEYBOARD_VALUE,
                                ),
                                _ => (SecondaryOwnership::Firmware, false),
                            };
                            let (was_synced, was_independent) =
                                state.take_secondary_plan(device_id);
                            let runner_live = state.runner_live();
                            let keyboard_owned_after = keyboard_start_pending
                                || (!keyboard_release_pending && state.keyboard_spec.is_some());
                            let driven_before = runner_live
                                && (was_independent
                                    || (was_synced && state.keyboard_spec.is_some()));
                            let driven_after = match (&ownership, &command) {
                                (SecondaryOwnership::Synced, _) => {
                                    state.sink_plan.synced.insert(device_id.clone());
                                    keyboard_owned_after
                                }
                                (
                                    SecondaryOwnership::Independent(effect_id),
                                    LightingHostCommand::ApplyDevice { settings, .. },
                                ) => {
                                    state.sink_plan.independent.insert(
                                        device_id.clone(),
                                        IndependentSinkEffect {
                                            effect_id: effect_id.clone(),
                                            settings: settings.clone(),
                                        },
                                    );
                                    true
                                }
                                _ => false,
                            };
                            state.bump_sink_plan();
                            if driven_after
                                || (ownership == SecondaryOwnership::Synced && unresolved_sync)
                            {
                                // A live runner applies the bumped plan itself; a pending Start* respawns.
                                let respawn =
                                    driven_after && !runner_live && !keyboard_start_pending;
                                secondary_runner_change = Some((true, respawn));
                            } else if driven_before {
                                secondary_runner_change = Some((false, true));
                            }
                        }
                    }
                    if let Some((skip_execute, respawn)) = secondary_runner_change {
                        let restarted = !respawn
                            || restart_runner(
                                &working,
                                &wake_worker,
                                backend.as_ref(),
                                &factories,
                                !keyboard_release_pending,
                                "Previous lighting effect is still stopping.",
                                Some(&command),
                            );
                        if skip_execute || !restarted {
                            working.lock().unwrap_or_else(|e| e.into_inner()).started_ms = None;
                            continue;
                        }
                    }

                    let stop_prev = match &command {
                        LightingHostCommand::ApplyDevice { device_id, .. }
                        | LightingHostCommand::ApplyOff { device_id } => is_keyboard_device_id(
                            device_id,
                            working
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .discovered
                                .as_deref(),
                        ),
                        LightingHostCommand::ReassertResume => true,
                        _ => false,
                    };
                    if stop_prev {
                        let prev = {
                            let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                            if matches!(&command, LightingHostCommand::ReassertResume) {
                                state.backlight_status = None;
                            }
                            state.keyboard_spec = None;
                            state.continuous_runner.take()
                        };
                        if let Some(runner) = prev {
                            if !runner.wait_stopped(Duration::from_millis(250)) {
                                let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                                state.continuous_runner = Some(runner);
                                state.pending_after_runner_stop = Some(command.clone());
                                state.started_ms = None;
                                state.error =
                                    Some("Previous lighting effect is still stopping.".into());
                                continue;
                            }
                            let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                            if state
                                .pending_after_runner_stop
                                .as_ref()
                                .is_some_and(|p| p.slot() == command.slot())
                            {
                                state.pending_after_runner_stop = None;
                            }
                            state.continuous_effect_active = false;
                        }
                    }

                    let rearm_brightness = match &command {
                        LightingHostCommand::ApplyDevice {
                            device_id,
                            settings,
                        } if settings.enabled => Some((device_id.clone(), settings.brightness)),
                        _ => None,
                    };
                    let outcome = backend.execute(&command, cancel);
                    let rearm_target = {
                        let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                        state.started_ms = None;
                        if let LightingHostCommand::RefreshBrightness { device_id } = &command {
                            if let Ok(Some(level)) = outcome {
                                state.brightness.insert(device_id.clone(), level);
                            } else {
                                state.brightness.remove(device_id);
                            }
                        }
                        if let Err(error) = &outcome {
                            state.error = Some(error.clone());
                            None
                        } else if let Some((device_id, brightness)) = rearm_brightness {
                            let is_keyboard =
                                is_keyboard_device_id(&device_id, state.discovered.as_deref());
                            if is_keyboard && !state.continuous_effect_active {
                                state
                                    .configured_backlight_timeout_seconds
                                    .map(|secs| (brightness.min(100) as u8, secs))
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    };
                    // Matches C# WmiController.RearmKeyboardTimeout: built-in keyboard writes
                    // disarm the EC countdown; skip when a continuous software effect owns it.
                    if let Some((brightness, secs)) = rearm_target
                        && !cancel.is_cancelled()
                        && backlight.try_set(brightness, secs)
                    {
                        let mut state = working.lock().unwrap_or_else(|e| e.into_inner());
                        state.backlight_status = Some(EcBacklightStatus {
                            enabled: true,
                            brightness: u16::from(brightness),
                            timeout_seconds: secs,
                        });
                    }
                    // Independent Dynamic Bar effects outlive keyboard firmware writes and resume.
                    if stop_prev && !keyboard_start_pending && !cancel.is_cancelled() {
                        let respawn = {
                            let state = working.lock().unwrap_or_else(|e| e.into_inner());
                            !state.runner_live() && !state.sink_plan.independent.is_empty()
                        };
                        if respawn {
                            restart_runner(
                                &working,
                                &wake_worker,
                                backend.as_ref(),
                                &factories,
                                false,
                                "Previous lighting effect is still stopping.",
                                None,
                            );
                        }
                    }
                }
            },
            Batch::merge,
        );
        let failed = status.clone();
        worker.set_on_panic(move |_| {
            let mut state = failed.lock().unwrap_or_else(|e| e.into_inner());
            state.started_ms = None;
            state.error = Some("Lighting operation panicked".into());
        });
        let worker = Arc::new(worker);
        status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .worker_ref = Some(Arc::downgrade(&worker));
        Self { worker, status }
    }

    /// Sets the configured EC keyboard backlight timeout used to rearm after built-in writes.
    pub fn configure_backlight_timeout(&self, timeout_seconds: u16) {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .configured_backlight_timeout_seconds = Some(timeout_seconds);
    }

    /// Release screen capture on the animation thread when the display turns off.
    pub fn set_display_off(&self, off: bool) {
        let mut state = self.status.lock().unwrap_or_else(|e| e.into_inner());
        if off != state.display_off {
            state.display_off = off;
            if let Some(runner) = state.continuous_runner.as_ref() {
                runner.wake.notify_all();
            }
        }
    }

    /// Marks whether a continuous software lighting effect owns idle timeout suppression.
    pub fn set_continuous_effect_active(&self, active: bool) {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .continuous_effect_active = active;
    }

    /// Registers the tray window woken after background discovery or effect changes.
    pub fn set_ui_wake_handle(&self, hwnd_raw: isize) {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ui_wake_hwnd = hwnd_raw;
    }

    pub fn is_continuous_effect_active(&self) -> bool {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .continuous_effect_active
    }

    pub fn live_keyboard_frame(&self) -> Option<KeyboardFrame> {
        let state = self.status.try_lock().ok()?;
        let runner = state.continuous_runner.as_ref()?;
        *runner.preview.try_lock().ok()?
    }

    pub fn idle_timeout_seconds(&self) -> u32 {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .idle_timeout_seconds
    }

    pub fn is_software_idle_dimmed(&self) -> bool {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .software_idle_dimmed
    }

    pub fn cached_backlight_status(&self) -> Option<EcBacklightStatus> {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .backlight_status
    }

    /// Returns `"Always On"`, `"Software"`, or `"Firmware"` matching C# `BacklightTimeoutOwner`.
    pub fn backlight_timeout_owner(&self, configured_timeout_seconds: u16) -> &'static str {
        if configured_timeout_seconds == 0 {
            "Always On"
        } else if self.is_continuous_effect_active() {
            "Software"
        } else {
            "Firmware"
        }
    }

    pub fn submit(&self, command: LightingHostCommand) -> bool {
        self.worker.submit(Batch {
            _owner: self.worker.clone(),
            commands: vec![command],
        })
    }

    pub fn request_discovery(&self) -> bool {
        self.submit(LightingHostCommand::DiscoverDevices)
    }

    pub fn discovered_devices(&self) -> Option<Vec<LightingDeviceInfo>> {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .discovered
            .clone()
    }

    pub fn discovered_revision(&self) -> u64 {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .discovered_revision
    }

    /// Covers queued work and gaps between commands, unlike the per-call stall timer.
    pub fn restore_work_pending(&self) -> bool {
        self.worker.is_running()
            || self
                .status
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pending_after_runner_stop
                .is_some()
    }

    pub fn take_error(&self) -> Option<String> {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .error
            .take()
    }

    pub fn cached_brightness(&self, device_id: &str) -> Option<u8> {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .brightness
            .get(device_id)
            .copied()
    }

    /// Use the same monotonic GetTickCount64 domain as the input services.
    pub fn in_flight_elapsed_ms(&self, now_ms: u64) -> Option<u64> {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .started_ms
            .map(|start| now_ms.saturating_sub(start))
    }

    pub fn is_stalled(&self, now_ms: u64, timeout_ms: u64) -> bool {
        self.in_flight_elapsed_ms(now_ms)
            .is_some_and(|elapsed| elapsed >= timeout_ms)
    }

    /// False means the existing owner is still finishing. Never replace it.
    pub fn shutdown(&self) -> bool {
        self.worker.cancel();
        if !self.worker.wait_idle_timeout(Duration::from_millis(50)) {
            return false;
        }
        let runner = self
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .continuous_runner
            .take();
        if let Some(runner) = runner
            && !runner.wait_stopped(Duration::from_millis(150))
        {
            self.status
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .continuous_runner = Some(runner);
            return false;
        }
        true
    }
}

impl Drop for LightingHost {
    fn drop(&mut self) {
        if let Some(runner) = self
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .continuous_runner
            .as_ref()
        {
            runner.request_stop_locked();
        }
        self.worker.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_lighting::devices::LightingControllerBackends;
    use std::sync::mpsc;

    const WAIT: Duration = Duration::from_secs(3);

    struct Fake {
        writes: mpsc::Sender<(String, u32, String)>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl LightingBackend for Fake {
        fn execute(
            &self,
            command: &LightingHostCommand,
            _: &CancellationToken,
        ) -> Result<Option<u8>, String> {
            match command {
                LightingHostCommand::ApplyDevice {
                    device_id,
                    settings,
                } => {
                    self.writes
                        .send((
                            device_id.clone(),
                            settings.brightness,
                            settings.color_hex.clone(),
                        ))
                        .unwrap();
                    if settings.brightness == 1 {
                        self.release.lock().unwrap().recv_timeout(WAIT).unwrap();
                    }
                    Ok(None)
                }
                LightingHostCommand::RefreshBrightness { .. } => Ok(Some(64)),
                _ => Err("unavailable".into()),
            }
        }
    }

    fn gated() -> (
        LightingHost,
        mpsc::Receiver<(String, u32, String)>,
        mpsc::Sender<()>,
    ) {
        let (writes, seen) = mpsc::channel();
        let (tx, release) = mpsc::channel();
        let host = LightingHost::new(Arc::new(Fake {
            writes,
            release: Mutex::new(release),
        }));
        (host, seen, tx)
    }

    fn apply(id: &str, brightness: u32) -> LightingHostCommand {
        LightingHostCommand::ApplyDevice {
            device_id: id.into(),
            settings: Box::new(DeviceLightingConfig {
                brightness,
                color_hex: format!("#{brightness:06x}"),
                ..Default::default()
            }),
        }
    }

    #[test]
    fn pending_runner_handoff_prevents_premature_resume_success() {
        let host = LightingHost::new(Arc::new(OemLightingController::new(
            LightingControllerBackends::default(),
        )));
        assert!(!host.restore_work_pending());
        host.status.lock().unwrap().pending_after_runner_stop =
            Some(LightingHostCommand::ReassertResume);
        assert_eq!(host.in_flight_elapsed_ms(0), None);
        assert!(host.restore_work_pending());
        host.status.lock().unwrap().pending_after_runner_stop = None;
        assert!(!host.restore_work_pending());
        assert!(host.shutdown());
    }

    #[test]
    fn lazy_startup_and_idle_shutdown_never_discover() {
        let backend = Arc::new(OemLightingController::new(
            LightingControllerBackends::default(),
        ));
        let host = LightingHost::new(backend.clone());
        assert!(!host.worker.is_running());
        assert_eq!(host.in_flight_elapsed_ms(0), None);
        assert!(host.shutdown());
        assert!(host.shutdown());
        assert!(!host.submit(apply("kb", 10)));
        assert_eq!(backend.discovery_state(), LightingDiscoveryState::Unknown);
    }

    #[test]
    fn coalesces_per_device_without_losing_readback() {
        let (host, seen, release) = gated();
        assert!(host.submit(apply("kb", 1)));
        assert_eq!(seen.recv_timeout(WAIT).unwrap().1, 1);
        assert!(host.submit(LightingHostCommand::RefreshBrightness {
            device_id: "kb".into()
        }));
        assert!(host.submit(apply("logo", 44)));
        assert!(host.submit(LightingHostCommand::ApplyOff {
            device_id: "kb".into()
        }));
        for n in 2..=100 {
            assert!(host.submit(apply("kb", n)));
        }
        release.send(()).unwrap();
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert_eq!(
            seen.try_iter().collect::<Vec<_>>(),
            [
                ("kb".into(), 100, "#000064".into()),
                ("logo".into(), 44, "#00002c".into())
            ]
        );
        assert_eq!(host.cached_brightness("kb"), Some(64));
        assert_eq!(host.take_error(), None);
        assert!(host.shutdown());
    }

    #[test]
    fn reports_controller_errors_without_stopping_worker() {
        let backend = Arc::new(OemLightingController::new(
            LightingControllerBackends::default(),
        ));
        let host = LightingHost::new(backend);
        assert!(host.submit(apply("missing", 30)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert!(host.take_error().is_some());
        assert!(host.submit(LightingHostCommand::ReassertResume));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert!(host.take_error().is_none());
    }

    #[test]
    fn discovery_retry_probes_the_controller_again_after_an_empty_snapshot() {
        use preysense_lighting::devices::{
            EcDiscoverySnapshot, EcDiscoverySource, LightingDeviceError,
        };
        use std::sync::atomic::AtomicUsize;

        #[derive(Debug, Default)]
        struct Unavailable(AtomicUsize);
        impl EcDiscoverySource for Unavailable {
            fn probe(&self) -> Result<Option<EcDiscoverySnapshot>, LightingDeviceError> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Ok(None)
            }
        }

        let source = Arc::new(Unavailable::default());
        let backend = OemLightingController::new(LightingControllerBackends {
            ec_source: Some(source.clone()),
            ..Default::default()
        });
        let cancel = CancellationToken::default();
        for attempts in 1..=2 {
            assert!(backend.discover_devices(&cancel).unwrap().is_empty());
            assert_eq!(source.0.load(Ordering::Relaxed), attempts);
        }
    }

    #[test]
    fn discovery_runs_lazily_and_bumps_revision_without_writes() {
        struct DiscoveryFake {
            discovered: usize,
        }
        impl LightingBackend for DiscoveryFake {
            fn execute(
                &self,
                _command: &LightingHostCommand,
                _cancel: &CancellationToken,
            ) -> Result<Option<u8>, String> {
                panic!("discovery must not invoke execute writes");
            }
            fn discover_devices(
                &self,
                _cancel: &CancellationToken,
            ) -> Result<Vec<LightingDeviceInfo>, String> {
                Ok(vec![LightingDeviceInfo {
                    id: "kb-1".into(),
                    name: "Per-Key RGB Keyboard".into(),
                    kind: "Keyboard".into(),
                    leds: Vec::new(),
                    modes: Vec::new(),
                    details: format!("probe={}", self.discovered),
                }])
            }
        }

        let host = LightingHost::new(Arc::new(DiscoveryFake { discovered: 1 }));
        assert_eq!(host.discovered_devices(), None);
        assert_eq!(host.discovered_revision(), 0);
        assert!(host.request_discovery());
        assert!(host.worker.wait_idle_timeout(WAIT));
        let devices = host.discovered_devices().expect("devices discovered");
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, "kb-1");
        assert_eq!(host.discovered_revision(), 1);
        assert_eq!(host.take_error(), None);
        assert!(host.shutdown());
    }

    #[test]
    fn stalled_call_retains_sole_worker_and_shutdown_discards_pending() {
        let (host, seen, release) = gated();
        let worker = Arc::downgrade(&host.worker);
        host.submit(apply("kb", 1));
        seen.recv_timeout(WAIT).unwrap();
        let start = host.status.lock().unwrap().started_ms.unwrap();
        assert!(host.restore_work_pending());
        assert!(!host.is_stalled(start + 99, 100));
        assert!(host.is_stalled(start + 100, 100));
        host.submit(apply("kb", 2));
        assert!(!host.shutdown());
        assert!(!host.submit(apply("kb", 3)));
        drop(host);
        assert!(worker.upgrade().is_some());
        release.send(()).unwrap();
        assert_eq!(
            seen.recv_timeout(WAIT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        assert!(worker.upgrade().is_none());
    }

    #[test]
    fn resolves_logical_config_keys_to_discovered_device_ids() {
        let mk = |id: &str, kind: &str, name: &str| LightingDeviceInfo {
            id: id.into(),
            name: name.into(),
            kind: kind.into(),
            leds: Vec::new(),
            modes: Vec::new(),
            details: String::new(),
        };
        let devices = vec![
            mk("acer-ec-keyboard", "Keyboard", "Built-in Keyboard"),
            mk("darfon-cover", "Logo", "Cover Logo"),
            mk("acer-ec-bar", "LightBar", "Dynamic Light Bar"),
            mk("acer-ec-mode", "Hotkey", "Mode Key"),
        ];
        assert_eq!(
            resolve_target_device_id("keyboard", &devices),
            Some("acer-ec-keyboard")
        );
        assert_eq!(
            resolve_target_device_id("cover", &devices),
            Some("darfon-cover")
        );
        assert_eq!(
            resolve_target_device_id("light_bar", &devices),
            Some("acer-ec-bar")
        );
        assert_eq!(
            resolve_target_device_id("turbo_key", &devices),
            Some("acer-ec-mode")
        );
        assert_eq!(
            resolve_target_device_id("acer-ec-keyboard", &devices),
            Some("acer-ec-keyboard")
        );
        assert_eq!(resolve_target_device_id("missing", &devices), None);
    }

    struct FakeBacklight {
        calls: Mutex<Vec<(u8, u16)>>,
        gets: Mutex<usize>,
        ack: bool,
        status: Mutex<Option<EcBacklightStatus>>,
    }

    impl FakeBacklight {
        fn new(ack: bool) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                gets: Mutex::new(0),
                ack,
                status: Mutex::new(Some(EcBacklightStatus {
                    enabled: true,
                    brightness: 80,
                    timeout_seconds: 30,
                })),
            })
        }
    }

    impl EcBacklightBackend for FakeBacklight {
        fn try_set(&self, brightness: u8, timeout_seconds: u16) -> bool {
            self.calls
                .lock()
                .unwrap()
                .push((brightness, timeout_seconds));
            if self.ack {
                *self.status.lock().unwrap() = Some(EcBacklightStatus {
                    enabled: true,
                    brightness: u16::from(brightness),
                    timeout_seconds,
                });
            }
            self.ack
        }
        fn try_get(&self) -> Option<EcBacklightStatus> {
            *self.gets.lock().unwrap() += 1;
            *self.status.lock().unwrap()
        }
    }

    #[test]
    fn backlight_timeout_is_lazy_writes_reads_and_rearms_on_keyboard_apply() {
        let (writes, seen) = mpsc::channel();
        let (_tx, release) = mpsc::channel();
        let bl = FakeBacklight::new(true);
        let host = LightingHost::with_backlight_backend(
            Arc::new(Fake {
                writes,
                release: Mutex::new(release),
            }),
            bl.clone(),
        );

        // Lazy: zero HID calls before explicit command or keyboard apply with timeout.
        assert!(bl.calls.lock().unwrap().is_empty());
        assert_eq!(*bl.gets.lock().unwrap(), 0);
        assert_eq!(host.cached_backlight_status(), None);
        assert_eq!(host.backlight_timeout_owner(0), "Always On");
        assert_eq!(host.backlight_timeout_owner(30), "Firmware");

        // Explicit SetBacklightTimeout & RefreshBacklightStatus round-trip.
        assert!(host.submit(LightingHostCommand::SetBacklightTimeout {
            brightness: 75,
            timeout_seconds: 45,
        }));
        assert!(host.submit(LightingHostCommand::RefreshBacklightStatus));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert_eq!(*bl.calls.lock().unwrap(), vec![(75, 45)]);
        assert_eq!(*bl.gets.lock().unwrap(), 1);
        assert_eq!(
            host.cached_backlight_status(),
            Some(EcBacklightStatus {
                enabled: true,
                brightness: 75,
                timeout_seconds: 45,
            })
        );

        // Keyboard apply automatically rearms configured timeout.
        assert!(host.submit(apply("keyboard", 60)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        let _ = seen.try_iter().collect::<Vec<_>>();
        assert_eq!(*bl.calls.lock().unwrap(), vec![(75, 45), (60, 45)]);

        // Continuous software effect skips EC rearm and owns timeout.
        host.set_continuous_effect_active(true);
        assert_eq!(host.backlight_timeout_owner(45), "Software");
        assert!(host.submit(apply("keyboard", 50)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert_eq!(bl.calls.lock().unwrap().len(), 2);

        // Idle dimming & wake transitions honor non-zero timeout.
        assert!(host.submit(LightingHostCommand::SetIdleTimeoutSeconds(30)));
        assert!(host.submit(LightingHostCommand::SetSoftwareIdleDimmed(true)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert_eq!(host.idle_timeout_seconds(), 30);
        assert!(host.is_software_idle_dimmed());
        assert!(host.submit(LightingHostCommand::SetSoftwareIdleDimmed(false)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert!(!host.is_software_idle_dimmed());
        assert!(host.submit(LightingHostCommand::SetSoftwareIdleDimmed(true)));
        assert!(host.submit(LightingHostCommand::SetIdleTimeoutSeconds(0)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert!(!host.is_software_idle_dimmed());
        assert!(host.shutdown());
    }

    #[test]
    fn resume_reassert_clears_cached_backlight_status() {
        let (writes, _seen) = mpsc::channel();
        let (_tx, release) = mpsc::channel();
        let bl = FakeBacklight::new(true);
        let host = LightingHost::with_backlight_backend(
            Arc::new(Fake {
                writes,
                release: Mutex::new(release),
            }),
            bl.clone(),
        );
        assert!(host.submit(LightingHostCommand::RefreshBacklightStatus));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert!(host.cached_backlight_status().is_some());

        assert!(host.submit(LightingHostCommand::ReassertResume));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert_eq!(host.cached_backlight_status(), None);
        assert_eq!(*bl.gets.lock().unwrap(), 1);
        assert!(host.shutdown());
    }

    type RecordedFrames = Arc<Mutex<Vec<(Vec<LightingRgb>, u8)>>>;

    #[derive(Clone)]
    struct RecordingSink {
        id: &'static str,
        kind: LightingSinkKind,
        leds: usize,
        fps: u32,
        frames: RecordedFrames,
    }

    impl RecordingSink {
        fn new(id: &'static str, kind: LightingSinkKind, leds: usize, fps: u32) -> Self {
            Self {
                id,
                kind,
                leds,
                fps,
                frames: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn frame_count(&self) -> usize {
            self.frames.lock().unwrap().len()
        }

        fn snapshot(&self) -> Vec<(Vec<LightingRgb>, u8)> {
            self.frames.lock().unwrap().clone()
        }
    }

    impl LightingTransportSink for RecordingSink {
        fn device_id(&self) -> &str {
            self.id
        }
        fn kind(&self) -> LightingSinkKind {
            self.kind
        }
        fn led_count(&self) -> usize {
            self.leds
        }
        fn max_target_fps(&self) -> u32 {
            self.fps
        }
        fn supports_hardware_effects(&self) -> bool {
            false
        }
        fn apply_frame(&mut self, cells: &[LightingRgb], brightness: u8) -> bool {
            self.frames
                .lock()
                .unwrap()
                .push((cells.to_vec(), brightness));
            true
        }
        fn apply_static(&mut self, colors: &[LightingRgb], brightness: u8) -> bool {
            self.frames
                .lock()
                .unwrap()
                .push((colors.to_vec(), brightness));
            true
        }
        fn apply_hardware_effect(
            &mut self,
            _: i32,
            _: LightingRgb,
            _: u8,
            _: u8,
            _: i32,
            _: bool,
        ) -> bool {
            false
        }
    }

    struct SinkBackend {
        sinks: Vec<RecordingSink>,
    }

    impl LightingBackend for SinkBackend {
        fn execute(
            &self,
            _: &LightingHostCommand,
            _: &CancellationToken,
        ) -> Result<Option<u8>, String> {
            Ok(None)
        }

        fn create_continuous_sinks(&self) -> Result<Vec<Box<dyn LightingTransportSink>>, String> {
            Ok(self
                .sinks
                .iter()
                .map(|s| Box::new(s.clone()) as Box<dyn LightingTransportSink>)
                .collect())
        }
    }

    struct FakeAudio {
        bass: f32,
        level: f32,
        calls: Arc<Mutex<usize>>,
    }

    impl AudioSpectrum for FakeAudio {
        fn copy_bands(&mut self, destination: &mut [f32]) {
            *self.calls.lock().unwrap() += 1;
            destination.fill(self.level);
        }
        fn bass(&self) -> f32 {
            self.bass
        }
        fn level(&self) -> f32 {
            self.level
        }
        fn volume(&self) -> f32 {
            self.level
        }
    }

    struct FakeKeys {
        presses: Vec<usize>,
    }

    impl KeyPressSource for FakeKeys {
        fn drain_presses(&mut self, out: &mut Vec<usize>) {
            out.append(&mut self.presses);
        }
    }

    #[test]
    fn parse_effect_settings_propagates_zone_count_and_overlay_settings() {
        let cfg = DeviceLightingConfig {
            color_hex: "#00AEC7".into(),
            secondary_color_hex: "#FF0080".into(),
            speed: 50,
            ..Default::default()
        };
        let s3 = parse_effect_settings(&cfg, 3);
        assert_eq!(s3.zone_count, 3);
        assert_eq!(s3.color, Rgb::new(0x00, 0xAE, 0xC7));
        assert_eq!(s3.color2, Rgb::new(0xFF, 0x00, 0x80));

        let ov = build_overlay_settings(&s3, "nitro-type-flash", DEFAULT_OVERLAY_COLORS, None);
        assert_eq!(ov.zone_count, 3);
        assert_eq!(ov.color, Rgb::new(0xFF, 0x00, 0x80));
        assert_eq!(ov.color2, Rgb::new(0xFF, 0x00, 0x80));

        let ov_paint = build_overlay_settings(&s3, "typ-paint", DEFAULT_OVERLAY_COLORS, None);
        assert_eq!(ov_paint.color, Rgb::new(0xFF, 0x00, 0x80));
        assert_eq!(ov_paint.color2, Rgb::new(0x00, 0xAE, 0xC7));
        assert_eq!(ov_paint.color3, Rgb::new(0x8C, 0x00, 0xFF));
        assert_eq!(ov_paint.color4, Rgb::new(0x00, 0xFF, 0x3C));

        assert!(resolve_overlay_effect(Some("ripple")).is_some());
        assert!(resolve_overlay_effect(Some("rainbow")).is_none());
        assert!(resolve_overlay_effect(Some("  ")).is_none());
        assert!(resolve_overlay_effect(None).is_none());
    }

    #[test]
    fn typing_overlay_keeps_static_runner_alive_and_propagates_key_hook_errors() {
        let kb = RecordingSink::new("kb-3z", LightingSinkKind::ZoneKeyboard, 3, 60);
        let backend = Arc::new(SinkBackend {
            sinks: vec![kb.clone()],
        });
        let key_err = ReactiveFactories {
            key: Arc::new(|| Err("WH_KEYBOARD_LL denied".into())),
            audio: Arc::new(|| Err("audio unused".into())),
            screen: Arc::new(|| Err("screen unused".into())),
        };
        let host =
            LightingHost::with_backends_and_factories(backend, FakeBacklight::new(true), key_err);
        assert!(host.submit(LightingHostCommand::StartSoftwareEffect {
            effect_id: "static".into(),
            settings: Box::new(DeviceLightingConfig {
                color_hex: "#00AEC7".into(),
                secondary_color_hex: "#FF0080".into(),
                ..Default::default()
            }),
            overlay_effect_id: Some("nitro-type-flash".into()),
        }));
        assert!(host.worker.wait_idle_timeout(WAIT));

        // Even though the base effect is `static` and the key hook failed, the overlay
        // keeps the continuous runner alive and surfaces the error to take_error().
        let deadline = Instant::now() + WAIT;
        let mut seen_err = None;
        while Instant::now() < deadline {
            if let Some(err) = host.take_error() {
                seen_err = Some(err);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(seen_err.as_deref(), Some("WH_KEYBOARD_LL denied"));
        assert!(host.is_continuous_effect_active());

        // Switching overlay live via SetTypingOverlay(None) works without errors.
        assert!(host.submit(LightingHostCommand::SetTypingOverlay(None)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        let stop_deadline = Instant::now() + WAIT;
        while host.is_continuous_effect_active() && Instant::now() < stop_deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !host.is_continuous_effect_active(),
            "runner should consume overlay removal and exit continuous mode for static base effect"
        );
        assert!(kb.frame_count() >= 1);
        assert!(host.shutdown());
    }

    #[test]
    fn synced_secondary_sinks_receive_frames_while_unsynced_are_skipped() {
        let kb = RecordingSink::new("kb-usb", LightingSinkKind::PerKeyKeyboard, 128, 60);
        let bar = RecordingSink::new("ec-bar", LightingSinkKind::LightBar, 4, 10);
        let logo = RecordingSink::new("darfon-cover", LightingSinkKind::CoverLogo, 3, 60);
        let hotkey = RecordingSink::new("acer-hid-65", LightingSinkKind::ModeKey, 1, 60);
        let backend = Arc::new(SinkBackend {
            sinks: vec![kb.clone(), bar.clone(), logo.clone(), hotkey.clone()],
        });
        let factories = ReactiveFactories {
            key: Arc::new(|| Ok(Box::new(FakeKeys { presses: vec![20] }))),
            audio: Arc::new(|| Err("unused".into())),
            screen: Arc::new(|| Err("screen unused".into())),
        };
        let host =
            LightingHost::with_backends_and_factories(backend, FakeBacklight::new(true), factories);
        // Mark LightBar + CoverLogo as synced with keyboard; keep ModeKey unsynced.
        assert!(host.submit(LightingHostCommand::ApplyDevice {
            device_id: "light_bar".into(),
            settings: Box::new(DeviceLightingConfig {
                enabled: true,
                sync_with_keyboard: true,
                ..Default::default()
            }),
        }));
        assert!(host.submit(LightingHostCommand::ApplyDevice {
            device_id: "cover".into(),
            settings: Box::new(DeviceLightingConfig {
                enabled: true,
                sync_with_keyboard: true,
                ..Default::default()
            }),
        }));
        assert!(host.submit(LightingHostCommand::StartSoftwareEffect {
            effect_id: "static".into(),
            settings: Box::new(DeviceLightingConfig {
                color_hex: "#001020".into(),
                secondary_color_hex: "#FF0080".into(),
                auto_color: false,
                ..Default::default()
            }),
            overlay_effect_id: Some("ripple".into()),
        }));
        assert!(host.worker.wait_idle_timeout(WAIT));

        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline
            && (kb.frame_count() == 0
                || bar.frame_count() == 0
                || logo.frame_count() == 0
                || !kb
                    .snapshot()
                    .iter()
                    .any(|(cells, _)| cells.iter().any(|c| c.r > 0x10)))
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(kb.frame_count() >= 1);
        // Delivery finishes on the sink worker before the engine collects its acknowledgement.
        let preview = loop {
            if let Some(frame) = host.live_keyboard_frame() {
                break frame;
            }
            assert!(
                Instant::now() < deadline,
                "missing keyboard delivery preview"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(kb.snapshot().iter().any(|(cells, _)| cells == &preview));
        assert!(bar.frame_count() >= 1);
        assert!(logo.frame_count() >= 1);
        assert_eq!(hotkey.frame_count(), 0);
        // Verify typing ripple actually altered at least one cell beyond base #001020.
        assert!(
            kb.snapshot()
                .iter()
                .any(|(cells, _)| cells.iter().any(|c| c.r > 0x10))
        );
        assert!(host.shutdown());
    }

    #[test]
    fn custom_animation_supports_timing_and_music_sync_modes() {
        let f0 = ContinuousAnimFrame {
            hold_ms: 50,
            fade_ms: 50,
            cells: vec![[255, 0, 0]; FRAME_CELL_COUNT],
        };
        let f1 = ContinuousAnimFrame {
            hold_ms: 50,
            fade_ms: 50,
            cells: vec![[0, 0, 255]; FRAME_CELL_COUNT],
        };
        let settings = EffectSettings::default();

        // Standard frame hold + fade timing.
        let mut plain = CustomAnimationEffect::new("Test".into(), vec![f0.clone(), f1.clone()], 0)
            .expect("valid animation");
        assert!(!plain.uses_audio());
        assert!(plain.is_continuous());
        let mut frame = Frame::new();
        plain.render(
            &mut frame,
            &mut EffectContext {
                time: 0.0,
                real_time: 0.0,
                delta_time: 0.02,
                settings: &settings,
                audio: None,
                presses: &[],
                screen: None,
            },
        );
        assert_eq!(frame.get(0), Rgb::new(255, 0, 0));
        plain.render(
            &mut frame,
            &mut EffectContext {
                time: 0.075,
                real_time: 0.075,
                delta_time: 0.055,
                settings: &settings,
                audio: None,
                presses: &[],
                screen: None,
            },
        );
        assert!(frame.get(0).r > 100 && frame.get(0).b > 100);

        // Pulse mode (3) keeps single-frame animation continuous and scales brightness by bass.
        let calls = Arc::new(Mutex::new(0usize));
        let mut audio_loud = FakeAudio {
            bass: 1.0,
            level: 0.8,
            calls: Arc::clone(&calls),
        };
        let mut pulse = CustomAnimationEffect::new("Pulse".into(), vec![f0.clone()], 3).unwrap();
        assert!(pulse.uses_audio());
        assert!(pulse.is_continuous());
        pulse.render(
            &mut frame,
            &mut EffectContext {
                time: 0.0,
                real_time: 0.0,
                delta_time: 0.016,
                settings: &settings,
                audio: Some(&mut audio_loud),
                presses: &[],
                screen: None,
            },
        );
        assert_eq!(frame.get(0), Rgb::new(255, 0, 0));

        let mut audio_quiet = FakeAudio {
            bass: 0.0,
            level: 0.0,
            calls: Arc::clone(&calls),
        };
        pulse.render(
            &mut frame,
            &mut EffectContext {
                time: 0.016,
                real_time: 0.016,
                delta_time: 0.016,
                settings: &settings,
                audio: Some(&mut audio_quiet),
                presses: &[],
                screen: None,
            },
        );
        assert!(frame.get(0).r < 80 && frame.get(0).r > 0);
        assert_eq!(*calls.lock().unwrap(), 2);

        // Beat mode (1) triggers on bass spike and fades into frame 1.
        let mut beat =
            CustomAnimationEffect::new("Beat".into(), vec![f0.clone(), f1.clone()], 1).unwrap();
        assert!(beat.uses_audio());
        let mut audio_beat = FakeAudio {
            bass: 0.9,
            level: 0.9,
            calls: Arc::clone(&calls),
        };
        beat.render(
            &mut frame,
            &mut EffectContext {
                time: 0.0,
                real_time: 0.0,
                delta_time: 0.05,
                settings: &settings,
                audio: Some(&mut audio_beat),
                presses: &[],
                screen: None,
            },
        );
        beat.render(
            &mut frame,
            &mut EffectContext {
                time: 0.025,
                real_time: 0.025,
                delta_time: 0.025,
                settings: &settings,
                audio: Some(&mut audio_beat),
                presses: &[],
                screen: None,
            },
        );
        assert!(frame.get(0).r > 0 && frame.get(0).b > 0);
        beat.render(
            &mut frame,
            &mut EffectContext {
                time: 0.055,
                real_time: 0.055,
                delta_time: 0.03,
                settings: &settings,
                audio: Some(&mut audio_beat),
                presses: &[],
                screen: None,
            },
        );
        assert_eq!(frame.get(0), Rgb::new(0, 0, 255));

        // Speed mode (2) advances faster at high audio level than silence.
        let mut speed_hi =
            CustomAnimationEffect::new("SpeedHi".into(), vec![f0.clone(), f1.clone()], 2).unwrap();
        let mut speed_lo = CustomAnimationEffect::new("SpeedLo".into(), vec![f0, f1], 2).unwrap();
        let mut hi_audio = FakeAudio {
            bass: 0.5,
            level: 1.0,
            calls: Arc::clone(&calls),
        };
        let mut lo_audio = FakeAudio {
            bass: 0.0,
            level: 0.0,
            calls: Arc::clone(&calls),
        };
        for _ in 0..2 {
            speed_hi.render(
                &mut frame,
                &mut EffectContext {
                    time: 0.0,
                    real_time: 0.0,
                    delta_time: 0.05,
                    settings: &settings,
                    audio: Some(&mut hi_audio),
                    presses: &[],
                    screen: None,
                },
            );
            speed_lo.render(
                &mut frame,
                &mut EffectContext {
                    time: 0.0,
                    real_time: 0.0,
                    delta_time: 0.05,
                    settings: &settings,
                    audio: Some(&mut lo_audio),
                    presses: &[],
                    screen: None,
                },
            );
        }
        assert!(speed_hi.elapsed_sec > speed_lo.elapsed_sec);
    }

    #[test]
    fn custom_animation_music_error_propagates_to_lighting_host() {
        let kb = RecordingSink::new("kb-usb", LightingSinkKind::PerKeyKeyboard, 128, 60);
        let backend = Arc::new(SinkBackend { sinks: vec![kb] });
        let factories = ReactiveFactories {
            key: Arc::new(|| Err("unused".into())),
            audio: Arc::new(|| Err("WASAPI unavailable".into())),
            screen: Arc::new(|| Err("screen unused".into())),
        };
        let host =
            LightingHost::with_backends_and_factories(backend, FakeBacklight::new(true), factories);
        assert!(host.submit(LightingHostCommand::StartCustomAnimation {
            name: "Pulse".into(),
            frames: vec![ContinuousAnimFrame {
                hold_ms: 100,
                fade_ms: 0,
                cells: vec![[0, 255, 0]; FRAME_CELL_COUNT],
            }],
            brightness: 80,
            music_sync: 3,
            overlay_effect_id: None,
        }));
        assert!(host.worker.wait_idle_timeout(WAIT));
        let deadline = Instant::now() + WAIT;
        let mut seen_err = None;
        while Instant::now() < deadline {
            if let Some(err) = host.take_error() {
                seen_err = Some(err);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(seen_err.as_deref(), Some("WASAPI unavailable"));
        assert!(host.shutdown());
    }

    #[test]
    fn batch_merge_orders_stop_and_discards_stale_typing_overlay() {
        let kb = RecordingSink::new("kb-usb", LightingSinkKind::PerKeyKeyboard, 128, 60);
        let backend = Arc::new(SinkBackend { sinks: vec![kb] });
        let host = LightingHost::with_backlight_backend(backend, FakeBacklight::new(true));
        let mk = |cmds| Batch {
            _owner: Arc::clone(&host.worker),
            commands: cmds,
        };
        let make_start = || LightingHostCommand::StartSoftwareEffect {
            effect_id: "wave".into(),
            settings: Box::default(),
            overlay_effect_id: Some("typ-ripple".into()),
        };
        // Stop queued after Start replaces Start (shared slot).
        let merged =
            mk(vec![make_start()]).merge(mk(vec![LightingHostCommand::StopContinuousEffect]));
        assert_eq!(merged.commands.len(), 1);
        assert!(matches!(
            merged.commands[0],
            LightingHostCommand::StopContinuousEffect
        ));
        // Start queued after stale SetTypingOverlay removes the stale overlay command.
        let merged2 =
            mk(vec![LightingHostCommand::SetTypingOverlay(None)]).merge(mk(vec![make_start()]));
        assert_eq!(merged2.commands.len(), 1);
        assert!(matches!(
            merged2.commands[0],
            LightingHostCommand::StartSoftwareEffect { .. }
        ));
        assert!(host.shutdown());
    }

    fn wait_until(mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + WAIT;
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for lighting");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn start_wave(brightness: u32) -> LightingHostCommand {
        LightingHostCommand::StartSoftwareEffect {
            effect_id: "wave".into(),
            settings: Box::new(DeviceLightingConfig {
                brightness,
                color_hex: "#00AEC7".into(),
                ..Default::default()
            }),
            overlay_effect_id: None,
        }
    }

    #[test]
    fn live_brightness_reaches_continuous_effect_sinks() {
        let kb = RecordingSink::new("kb-live", LightingSinkKind::PerKeyKeyboard, 128, 60);
        let host = LightingHost::with_backlight_backend(
            Arc::new(SinkBackend {
                sinks: vec![kb.clone()],
            }),
            FakeBacklight::new(true),
        );
        assert!(host.submit(start_wave(80)));
        wait_until(|| kb.snapshot().last().is_some_and(|f| f.1 == 80));
        assert!(host.submit(LightingHostCommand::SetContinuousBrightness(25)));
        wait_until(|| kb.snapshot().last().is_some_and(|f| f.1 == 25));
        assert!(host.shutdown());
    }

    #[test]
    fn effect_start_and_discovery_wake_ui_loop() {
        let probe = crate::services::game_launch_watcher::WakeProbe::new();
        let kb = RecordingSink::new("kb-wake", LightingSinkKind::PerKeyKeyboard, 128, 60);
        let host = LightingHost::with_backlight_backend(
            Arc::new(SinkBackend { sinks: vec![kb] }),
            FakeBacklight::new(true),
        );
        host.set_ui_wake_handle(probe.raw());
        assert!(host.submit(start_wave(50)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert!(probe.take_wake());
        assert!(host.request_discovery());
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert!(probe.take_wake());
        host.set_ui_wake_handle(0);
        assert!(host.shutdown());
    }

    struct FlakyDimSink {
        inner: RecordingSink,
        failures: Arc<AtomicU8>,
    }

    impl LightingTransportSink for FlakyDimSink {
        fn device_id(&self) -> &str {
            self.inner.device_id()
        }
        fn kind(&self) -> LightingSinkKind {
            self.inner.kind()
        }
        fn led_count(&self) -> usize {
            self.inner.led_count()
        }
        fn max_target_fps(&self) -> u32 {
            self.inner.max_target_fps()
        }
        fn supports_hardware_effects(&self) -> bool {
            false
        }
        fn apply_frame(&mut self, cells: &[LightingRgb], brightness: u8) -> bool {
            if brightness == 0 && self.failures.load(Ordering::Acquire) > 0 {
                self.failures.fetch_sub(1, Ordering::AcqRel);
                return false;
            }
            self.inner.apply_frame(cells, brightness)
        }
        fn apply_static(&mut self, colors: &[LightingRgb], brightness: u8) -> bool {
            self.inner.apply_static(colors, brightness)
        }
        fn apply_hardware_effect(
            &mut self,
            _: i32,
            _: LightingRgb,
            _: u8,
            _: u8,
            _: i32,
            _: bool,
        ) -> bool {
            false
        }
    }

    struct FlakyDimBackend {
        sink: RecordingSink,
        failures: Arc<AtomicU8>,
    }

    impl LightingBackend for FlakyDimBackend {
        fn execute(
            &self,
            _: &LightingHostCommand,
            _: &CancellationToken,
        ) -> Result<Option<u8>, String> {
            Ok(None)
        }

        fn create_continuous_sinks(&self) -> Result<Vec<Box<dyn LightingTransportSink>>, String> {
            Ok(vec![Box::new(FlakyDimSink {
                inner: self.sink.clone(),
                failures: Arc::clone(&self.failures),
            })])
        }
    }

    #[test]
    fn idle_dim_retries_failed_off_frame_and_stops_promptly() {
        let kb = RecordingSink::new("kb-dim", LightingSinkKind::PerKeyKeyboard, 128, 60);
        let failures = Arc::new(AtomicU8::new(1));
        let host = LightingHost::with_backlight_backend(
            Arc::new(FlakyDimBackend {
                sink: kb.clone(),
                failures: Arc::clone(&failures),
            }),
            FakeBacklight::new(true),
        );
        assert!(host.submit(LightingHostCommand::SetIdleTimeoutSeconds(30)));
        assert!(host.submit(start_wave(70)));
        wait_until(|| kb.frame_count() > 0);
        assert!(host.submit(LightingHostCommand::SetSoftwareIdleDimmed(true)));
        wait_until(|| kb.snapshot().last().is_some_and(|f| f.1 == 0));
        assert_eq!(failures.load(Ordering::Acquire), 0);
        assert!(host.shutdown());
    }

    /// Records firmware writes (blocking on `gate` writes when armed) and hands out sinks.
    struct OwnershipBackend {
        sinks: Vec<RecordingSink>,
        executed: Mutex<Vec<String>>,
        gate: Mutex<Option<mpsc::Receiver<()>>>,
    }

    impl OwnershipBackend {
        fn new(sinks: Vec<RecordingSink>) -> Arc<Self> {
            Arc::new(Self {
                sinks,
                executed: Mutex::new(Vec::new()),
                gate: Mutex::new(None),
            })
        }

        fn executed(&self) -> Vec<String> {
            self.executed.lock().unwrap().clone()
        }
    }

    impl LightingBackend for OwnershipBackend {
        fn execute(
            &self,
            command: &LightingHostCommand,
            _: &CancellationToken,
        ) -> Result<Option<u8>, String> {
            if let LightingHostCommand::ApplyDevice { device_id, .. }
            | LightingHostCommand::ApplyOff { device_id } = command
            {
                self.executed.lock().unwrap().push(device_id.clone());
                if device_id == "gate"
                    && let Some(gate) = self.gate.lock().unwrap().as_ref()
                {
                    gate.recv_timeout(WAIT).unwrap();
                }
            }
            Ok(None)
        }

        fn create_continuous_sinks(&self) -> Result<Vec<Box<dyn LightingTransportSink>>, String> {
            Ok(self
                .sinks
                .iter()
                .map(|s| Box::new(s.clone()) as Box<dyn LightingTransportSink>)
                .collect())
        }
    }

    fn quiet_factories() -> ReactiveFactories {
        ReactiveFactories {
            key: Arc::new(|| Err("keys unused".into())),
            audio: Arc::new(|| Err("audio unused".into())),
            screen: Arc::new(|| Err("screen unused".into())),
        }
    }

    fn ownership_host(sinks: Vec<RecordingSink>) -> (LightingHost, Arc<OwnershipBackend>) {
        let backend = OwnershipBackend::new(sinks);
        let host = LightingHost::with_backends_and_factories(
            backend.clone(),
            FakeBacklight::new(true),
            quiet_factories(),
        );
        (host, backend)
    }

    fn bar_command(settings: DeviceLightingConfig) -> LightingHostCommand {
        LightingHostCommand::ApplyDevice {
            device_id: "light_bar".into(),
            settings: Box::new(settings),
        }
    }

    fn synced_bar(mode: i32) -> LightingHostCommand {
        bar_command(DeviceLightingConfig {
            enabled: true,
            mode,
            sync_with_keyboard: true,
            ..Default::default()
        })
    }

    fn firmware_bar() -> LightingHostCommand {
        bar_command(DeviceLightingConfig {
            enabled: true,
            mode: 1,
            ..Default::default()
        })
    }

    fn independent_bar(effect_id: &str, brightness: u32) -> LightingHostCommand {
        bar_command(DeviceLightingConfig {
            enabled: true,
            mode: crate::lighting_device_state::SECONDARY_MODE_SOFTWARE_VALUE,
            brightness,
            software_effect_id: Some(effect_id.into()),
            ..Default::default()
        })
    }

    fn assert_frames_settle(sink: &RecordingSink) {
        let frames = sink.frame_count();
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(sink.frame_count(), frames, "{} still receives frames", sink.id);
    }

    #[test]
    fn secondary_ownership_limits_independent_effects_to_light_bars() {
        let independent = DeviceLightingConfig {
            enabled: true,
            software_effect_id: Some("wave".into()),
            ..Default::default()
        };
        assert_eq!(
            secondary_ownership("light_bar", &independent, None),
            SecondaryOwnership::Independent("wave".into())
        );
        assert_eq!(
            secondary_ownership("cover", &independent, None),
            SecondaryOwnership::Independent("wave".into())
        );
        let unknown = DeviceLightingConfig {
            software_effect_id: Some("not-an-effect".into()),
            ..independent.clone()
        };
        assert_eq!(
            secondary_ownership("light_bar", &unknown, None),
            SecondaryOwnership::Firmware
        );
        let disabled = DeviceLightingConfig {
            enabled: false,
            sync_with_keyboard: true,
            ..independent.clone()
        };
        assert_eq!(
            secondary_ownership("light_bar", &disabled, None),
            SecondaryOwnership::Firmware
        );
        let synced = DeviceLightingConfig {
            sync_with_keyboard: true,
            ..independent
        };
        assert_eq!(
            secondary_ownership("light_bar", &synced, None),
            SecondaryOwnership::Synced
        );
    }

    #[test]
    fn synced_secondary_skips_firmware_while_keyboard_effect_runs_and_joins_live() {
        let kb = RecordingSink::new("kb-sync", LightingSinkKind::PerKeyKeyboard, 128, 60);
        let bar = RecordingSink::new("bar-sync", LightingSinkKind::LightBar, 4, 30);
        let (host, backend) = ownership_host(vec![kb.clone(), bar.clone()]);
        assert!(host.submit(start_wave(80)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        wait_until(|| kb.frame_count() > 0);
        assert_eq!(bar.frame_count(), 0);

        // Synced after the effect started, without any earlier submit for the bar.
        assert!(host.submit(synced_bar(
            crate::lighting_device_state::SECONDARY_MODE_SYNC_WITH_KEYBOARD_VALUE
        )));
        assert!(host.worker.wait_idle_timeout(WAIT));
        wait_until(|| bar.frame_count() > 0);
        assert!(backend.executed().is_empty());
        assert!(host.is_continuous_effect_active());

        // Leaving sync stops runner frames before the firmware write lands.
        assert!(host.submit(firmware_bar()));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert_eq!(backend.executed(), vec!["light_bar".to_owned()]);
        let kb_frames = kb.frame_count();
        wait_until(|| kb.frame_count() > kb_frames);
        assert_frames_settle(&bar);
        assert!(host.take_error().is_none());
        assert!(host.shutdown());
    }

    #[test]
    fn synced_secondary_uses_firmware_while_keyboard_runs_hardware() {
        let kb = RecordingSink::new("kb-hw", LightingSinkKind::PerKeyKeyboard, 128, 60);
        let bar = RecordingSink::new("bar-hw", LightingSinkKind::LightBar, 4, 30);
        let (host, backend) = ownership_host(vec![kb.clone(), bar.clone()]);
        assert!(host.submit(synced_bar(4)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert_eq!(backend.executed(), vec!["light_bar".to_owned()]);
        // The unresolved sentinel never reaches firmware.
        assert!(host.submit(synced_bar(
            crate::lighting_device_state::SECONDARY_MODE_SYNC_WITH_KEYBOARD_VALUE
        )));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert_eq!(backend.executed(), vec!["light_bar".to_owned()]);
        assert_eq!(bar.frame_count(), 0);
        assert_eq!(kb.frame_count(), 0);
        assert!(!host.is_continuous_effect_active());
        assert!(host.shutdown());
    }

    #[test]
    fn independent_light_bar_effect_runs_alone_and_outlives_keyboard_changes() {
        let kb = RecordingSink::new("kb-ind", LightingSinkKind::PerKeyKeyboard, 128, 60);
        let bar = RecordingSink::new("bar-ind", LightingSinkKind::LightBar, 4, 30);
        let (host, backend) = ownership_host(vec![kb.clone(), bar.clone()]);
        assert!(host.submit(independent_bar("wave", 70)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        wait_until(|| bar.frame_count() > 1);
        assert!(backend.executed().is_empty());
        assert_eq!(kb.frame_count(), 0);
        assert!(bar.snapshot().iter().all(|(_, brightness)| *brightness == 70));
        // The keyboard is not running a software effect, so firmware keeps the timeout.
        assert!(!host.is_continuous_effect_active());

        // A keyboard firmware write restarts only the bar effect.
        assert!(host.submit(LightingHostCommand::ApplyDevice {
            device_id: "keyboard".into(),
            settings: Box::new(DeviceLightingConfig {
                enabled: true,
                mode: 1,
                brightness: 50,
                ..Default::default()
            }),
        }));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert_eq!(backend.executed(), vec!["keyboard".to_owned()]);
        let frames = bar.frame_count();
        wait_until(|| bar.frame_count() > frames);
        assert_eq!(kb.frame_count(), 0);

        // A keyboard effect runs alongside it and stopping it keeps the bar animating.
        assert!(host.submit(start_wave(80)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        wait_until(|| kb.frame_count() > 0);
        assert!(host.is_continuous_effect_active());
        assert!(host.submit(LightingHostCommand::StopContinuousEffect));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert!(!host.is_continuous_effect_active());
        let frames = bar.frame_count();
        wait_until(|| bar.frame_count() > frames);
        assert_frames_settle(&kb);

        // Turning the bar off stops its frames and reaches firmware.
        assert!(host.submit(LightingHostCommand::ApplyOff {
            device_id: "light_bar".into(),
        }));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert_eq!(
            backend.executed(),
            vec!["keyboard".to_owned(), "light_bar".to_owned()]
        );
        assert_frames_settle(&bar);
        assert!(host.take_error().is_none());
        assert!(host.shutdown());
    }

    #[test]
    fn independent_light_bar_effect_switches_live_without_firmware_writes() {
        let bar = RecordingSink::new("bar-live", LightingSinkKind::LightBar, 4, 30);
        let (host, backend) = ownership_host(vec![bar.clone()]);
        assert!(host.submit(independent_bar("wave", 40)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        wait_until(|| bar.frame_count() > 0);
        assert!(host.submit(independent_bar("wave", 90)));
        assert!(host.worker.wait_idle_timeout(WAIT));
        wait_until(|| bar.snapshot().last().is_some_and(|(_, b)| *b == 90));
        // Firmware ownership stops the runner before the hardware write.
        assert!(host.submit(firmware_bar()));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert_eq!(backend.executed(), vec!["light_bar".to_owned()]);
        assert_frames_settle(&bar);
        assert!(host.shutdown());
    }

    #[test]
    fn synced_secondary_batched_with_effect_start_waits_for_the_new_effect() {
        let kb = RecordingSink::new("kb-batch", LightingSinkKind::PerKeyKeyboard, 128, 60);
        let bar = RecordingSink::new("bar-batch", LightingSinkKind::LightBar, 4, 30);
        let (host, backend) = ownership_host(vec![kb.clone(), bar.clone()]);
        let (release, gate) = mpsc::channel();
        *backend.gate.lock().unwrap() = Some(gate);
        assert!(host.submit(LightingHostCommand::ApplyOff {
            device_id: "gate".into(),
        }));
        wait_until(|| backend.executed().contains(&"gate".to_owned()));
        // Both merge into one pending batch; the bar sorts before the effect start.
        assert!(host.submit(synced_bar(
            crate::lighting_device_state::SECONDARY_MODE_SYNC_WITH_KEYBOARD_VALUE
        )));
        assert!(host.submit(start_wave(80)));
        release.send(()).unwrap();
        assert!(host.worker.wait_idle_timeout(WAIT));
        wait_until(|| kb.frame_count() > 0 && bar.frame_count() > 0);
        assert_eq!(backend.executed(), vec!["gate".to_owned()]);
        assert!(host.shutdown());
    }

    #[test]
    fn frame_period_for_uses_fractional_periods_and_clamps_fps() {
        assert_eq!(frame_period_for(0), Duration::from_secs(1));
        assert_eq!(frame_period_for(1), Duration::from_secs(1));
        assert_eq!(frame_period_for(10), Duration::from_millis(100));
        assert_eq!(frame_period_for(12), Duration::from_nanos(83_333_333));
        assert_eq!(frame_period_for(15), Duration::from_nanos(66_666_667));
        assert_eq!(frame_period_for(24), Duration::from_nanos(41_666_667));
        assert_eq!(frame_period_for(30), Duration::from_nanos(33_333_333));
        assert_eq!(frame_period_for(60), Duration::from_nanos(16_666_667));
        assert_eq!(frame_period_for(120), frame_period_for(60));
    }

    #[test]
    fn frame_pacer_keeps_rolling_deadline_without_drift_on_jitter() {
        let period = frame_period_for(60);
        let t0 = Instant::now();
        let mut pacer = FramePacer::new(period, t0);
        let mut target = t0;
        for frame in 1u32..=600 {
            target += period;
            // Alternate 0..4 ms late wakeups (always under one full period).
            let jitter = Duration::from_micros(u64::from((frame * 997) % 4_000));
            let woke = target + jitter;
            assert_eq!(pacer.remaining(woke), Duration::ZERO);
            let dt = pacer.begin_frame(woke);
            assert!((0.001..=0.2).contains(&dt));
            // Next deadline stays anchored to exact rolling schedule.
            assert_eq!(pacer.next_deadline, target + period);
            // Early wakeup before next deadline still reports positive wait (no spinning).
            let early = pacer.next_deadline - Duration::from_millis(1);
            assert_eq!(pacer.remaining(early), Duration::from_millis(1));
        }
    }

    #[test]
    fn frame_pacer_drops_backlog_after_stall_without_bursts() {
        let period = frame_period_for(60);
        let t0 = Instant::now();
        let mut pacer = FramePacer::new(period, t0);

        // Stall by 500 ms (~30 missed frames).
        let stalled = t0 + Duration::from_millis(500);
        assert_eq!(pacer.remaining(stalled), Duration::ZERO);
        let dt = pacer.begin_frame(stalled);
        assert_eq!(dt, 0.2, "stalled frame delta must stay clamped");
        // Re-anchors one full period ahead instead of firing catch-up frames.
        assert_eq!(pacer.remaining(stalled), period);

        // Resuming on cadence advances normally from the re-anchored deadline.
        let next = stalled + period;
        assert_eq!(pacer.remaining(next), Duration::ZERO);
        let next_dt = pacer.begin_frame(next);
        assert!((next_dt - period.as_secs_f64()).abs() < 1e-6);
        assert_eq!(pacer.remaining(next), period);
    }

    #[test]
    fn frame_pacer_set_period_and_reset_preserve_responsiveness_and_bounds() {
        let t0 = Instant::now();
        let slow = frame_period_for(10);
        let fast = frame_period_for(60);
        let mut pacer = FramePacer::new(slow, t0);

        // Switching 10 -> 60 FPS immediately pulls the deadline closer.
        let change_at = t0 + Duration::from_millis(5);
        pacer.set_period(fast, change_at);
        assert_eq!(pacer.next_deadline, change_at + fast);

        // Switching 60 -> 10 FPS keeps an already-closer deadline.
        let sooner = change_at + Duration::from_millis(2);
        pacer.set_period(slow, sooner);
        assert_eq!(pacer.next_deadline, change_at + fast);

        // Reset after an idle gap discards elapsed time and arms one fresh period.
        let resumed = t0 + Duration::from_secs(60);
        pacer.reset(resumed);
        assert_eq!(pacer.remaining(resumed), slow);
        let dt = pacer.begin_frame(resumed + slow);
        assert!((dt - slow.as_secs_f64()).abs() < 1e-6);
    }

    #[test]
    fn batch_with_start_software_effect_skips_stale_keyboard_apply() {
        struct BatchBackend {
            execs: Arc<Mutex<Vec<String>>>,
        }
        impl LightingBackend for BatchBackend {
            fn execute(
                &self,
                command: &LightingHostCommand,
                _: &CancellationToken,
            ) -> Result<Option<u8>, String> {
                match command {
                    LightingHostCommand::ApplyDevice { device_id, .. } => {
                        self.execs.lock().unwrap().push(format!("apply:{device_id}"));
                    }
                    LightingHostCommand::ApplyOff { device_id } => {
                        self.execs.lock().unwrap().push(format!("off:{device_id}"));
                    }
                    _ => {}
                }
                Ok(None)
            }
            fn discover_devices(
                &self,
                _: &CancellationToken,
            ) -> Result<Vec<LightingDeviceInfo>, String> {
                Ok(vec![LightingDeviceInfo {
                    id: "kb-usb".into(),
                    name: "USB KB".into(),
                    kind: "Keyboard".into(),
                    details: String::new(),
                    leds: Vec::new(),
                    modes: Vec::new(),
                }])
            }
            fn create_continuous_sinks(
                &self,
            ) -> Result<Vec<Box<dyn LightingTransportSink>>, String> {
                Ok(vec![Box::new(RecordingSink::new(
                    "kb-usb",
                    LightingSinkKind::PerKeyKeyboard,
                    128,
                    60,
                ))])
            }
        }
        let execs = Arc::new(Mutex::new(Vec::<String>::new()));
        let host = LightingHost::with_backlight_backend(
            Arc::new(BatchBackend {
                execs: Arc::clone(&execs),
            }),
            FakeBacklight::new(true),
        );
        assert!(host.request_discovery());
        assert!(host.worker.wait_idle_timeout(WAIT));

        assert!(host.worker.submit(Batch {
            _owner: host.worker.clone(),
            commands: vec![
                LightingHostCommand::ApplyDevice {
                    device_id: "kb-usb".into(),
                    settings: Box::new(DeviceLightingConfig {
                        enabled: true,
                        mode: 1,
                        brightness: 100,
                        ..Default::default()
                    }),
                },
                LightingHostCommand::StartSoftwareEffect {
                    effect_id: "rainbow".into(),
                    settings: Box::new(DeviceLightingConfig {
                        enabled: true,
                        mode: -1,
                        brightness: 100,
                        software_effect_id: Some("rainbow".into()),
                        ..Default::default()
                    }),
                    overlay_effect_id: None,
                },
            ],
        }));
        assert!(host.worker.wait_idle_timeout(WAIT));
        assert!(
            execs.lock().unwrap().is_empty(),
            "stale keyboard ApplyDevice should be skipped when StartSoftwareEffect is pending: {:?}",
            execs.lock().unwrap()
        );
        assert!(host.shutdown());
    }
}
