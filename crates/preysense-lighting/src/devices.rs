// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pluggable lighting device sessions, [`LightingTransportSink`] adapters,
//! [`AcerLightingPipeClient`], [`AcerEcHidBacklight`], and
//! [`OemLightingController`].
//!
//! All wire-format encoders/decoders and capability parsers are reused directly
//! from [`crate::transports`] — no protocol codecs are duplicated here.
//!
//! Win32 availability notes (reflecting `preysense-platform/Cargo.toml` without
//! mutating any `Cargo.toml`):
//! - Enabled & used directly on Windows: HID (`HidD_*` / `HidP_*` / SetupAPI via
//!   `preysense_platform::hid`), file I/O (`CreateFileW` / `WriteFile`), named
//!   vendor mutexes (`OpenMutexW` / `WaitForSingleObject` / `ReleaseMutex`),
//!   read-only service status queries (`OpenSCManagerW` / `OpenServiceW` /
//!   `QueryServiceStatusEx`), and COM/WMI (`IWbemLocator` / `IWbemServices` /
//!   `IWbemClassObject`).
//! - Left behind trait boundaries:
//!   - [`PipeTransport`] — `Win32_System_Pipes` (`SetNamedPipeHandleState`,
//!     `PIPE_READMODE_MESSAGE`, `WaitNamedPipeW`) is not enabled in
//!     `preysense-platform/Cargo.toml`.
//!   - [`PhysicalMemoryByteAccess`] — physical memory access lives in the
//!     sibling `preysense-driver` crate, which `preysense-lighting` does not
//!     depend on.

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use preysense_config::schema::DeviceLightingConfig;
use preysense_contracts::lighting::{LightingRgb, LightingSinkKind};
use preysense_contracts::traits::LightingTransportSink;
use preysense_contracts::transport_health::TransportHealthThresholds;
use preysense_platform::power::AsyncChangeSignal;
use preysense_platform::sha256::sha256_bytes;
use thiserror::Error;

use crate::effects::{BuiltInEffect, EffectRegistry, rgb_parse_hex};
use crate::engine::{
    EC_WMI_MAX_FPS, ENE_MAX_FPS, FrameProjection, HID_BAR_LOGO_MAX_FPS, USB_PER_KEY_MAX_FPS,
};
use crate::layouts::OemKeyBridge;
use crate::transports::{
    AcerEcLightingCapabilities, AcerEcLightingProtocol, AcerHidLightingBaseInfo,
    AcerHidLightingCapabilities, AcerHidLightingMode, AcerHidLightingProtocol,
    AcerLightingPipeProtocol, DarfonCoverLogoProtocol, DarfonLightbarKind, DarfonLightbarProtocol,
    EnekCollectionCandidate, EnekRgbProtocol, EnekTargetSelection, LightingDeviceInfo,
    LightingLedInfo, LightingModeInfo, LightingSinkHelpers, ModeKeyLighting, OemUsbHardwareMode,
    OemUsbKey, OemUsbKeyboardFamily, OemUsbLightingProtocol, build_ec_modes,
    is_dynamic_lighting_model, should_defer_to_windows_dynamic_lighting, transport_gate,
};

/// Service name queried (never started) when checking for an existing Acer lighting service.
pub const ACER_LIGHTING_SERVICE_NAME: &str = "AcerLightingService";

/// Registry subkey under `HKCU` holding Windows 11 Dynamic Lighting master ownership state.
pub const WINDOWS_DYNAMIC_LIGHTING_SUBKEY: &str = r"Software\Microsoft\Lighting";

/// Registry DWORD value name under [`WINDOWS_DYNAMIC_LIGHTING_SUBKEY`] (`!= 0` means enabled).
pub const WINDOWS_DYNAMIC_LIGHTING_VALUE: &str = "AmbientLightingEnabled";

/// Injectable read-only probe for Windows 11 Dynamic Lighting ownership
/// (`HKCU\Software\Microsoft\Lighting\AmbientLightingEnabled`).
pub trait DynamicLightingProbe: Send + Sync + fmt::Debug {
    /// Returns `true` when Windows 11 Dynamic Lighting is enabled (`!= 0`), defaulting to `false`
    /// when the registry key/value is absent or unreadable.
    fn is_ambient_lighting_enabled(&self) -> bool;
}

/// Live Windows registry reader for `HKCU\Software\Microsoft\Lighting\AmbientLightingEnabled`.
#[derive(Debug, Default)]
pub struct WindowsDynamicLightingProbe;

impl DynamicLightingProbe for WindowsDynamicLightingProbe {
    fn is_ambient_lighting_enabled(&self) -> bool {
        is_windows_dynamic_lighting_enabled()
    }
}

/// Reads `HKCU\Software\Microsoft\Lighting\AmbientLightingEnabled` strictly read-only.
/// Returns `true` only when the DWORD value exists and is non-zero; defaults to `false` if absent.
pub fn is_windows_dynamic_lighting_enabled() -> bool {
    #[cfg(windows)]
    {
        use preysense_platform::win32::to_wide_null;
        use preysense_platform::windows::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, REG_VALUE_TYPE, RegCloseKey,
            RegOpenKeyExW, RegQueryValueExW,
        };
        use preysense_platform::windows_core::PCWSTR;

        let subkey = to_wide_null(WINDOWS_DYNAMIC_LIGHTING_SUBKEY);
        let mut hkey = HKEY::default();
        // SAFETY: Opens `HKCU\Software\Microsoft\Lighting` strictly read-only (`KEY_READ`).
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
        };
        if status.is_err() || hkey.is_invalid() {
            return false;
        }
        struct RegKeyGuard(HKEY);
        impl Drop for RegKeyGuard {
            fn drop(&mut self) {
                // SAFETY: Exclusively owns `self.0` returned by `RegOpenKeyExW`.
                unsafe {
                    let _ = RegCloseKey(self.0);
                }
            }
        }
        let _guard = RegKeyGuard(hkey);

        let value_name = to_wide_null(WINDOWS_DYNAMIC_LIGHTING_VALUE);
        let mut value_type = REG_VALUE_TYPE::default();
        let mut data = [0u8; 4];
        let mut data_len = data.len() as u32;
        // SAFETY: `data` holds `data_len` (4) writable bytes for the `REG_DWORD` read.
        let read_status = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(value_name.as_ptr()),
                None,
                Some(&mut value_type),
                Some(data.as_mut_ptr()),
                Some(&mut data_len),
            )
        };
        read_status.is_ok()
            && value_type == REG_DWORD
            && data_len == 4
            && u32::from_le_bytes(data) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Returns `true` when `product_name` is a Windows 11 Dynamic Lighting model
/// (`PH16-73`, `PH18-73`, `PH18-I71`, `PH18-I72`, `PT14-52T`) and Windows Dynamic Lighting
/// (`AmbientLightingEnabled`) is enabled. Pass a custom `probe` in unit tests.
pub fn is_dynamic_lighting_owning_device(
    product_name: Option<&str>,
    probe: Option<&dyn DynamicLightingProbe>,
) -> bool {
    if !is_dynamic_lighting_model(product_name) {
        return false;
    }
    let enabled = match probe {
        Some(p) => p.is_ambient_lighting_enabled(),
        None => is_windows_dynamic_lighting_enabled(),
    };
    should_defer_to_windows_dynamic_lighting(product_name, enabled)
}

/// Default timeout for [`AcerLightingPipeClient`] requests.
pub const DEFAULT_PIPE_TIMEOUT: Duration = Duration::from_secs(3);

/// Shared error type across lighting device I/O, discovery, and validation.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum LightingDeviceError {
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("device is closed: {0}")]
    Closed(&'static str),
    #[error("I/O error: {0}")]
    Io(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("resource busy: {0}")]
    Busy(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("device rejected update: {0}")]
    Rejected(String),
}

// ── Shared Utilities (Pure, Zero Unsafe) ──────────────────────────────────────

/// Monotonic timing & sleep abstraction so retry/commit delays are deterministic in tests.
pub trait DeviceTiming: Send + Sync + fmt::Debug {
    fn now_ms(&self) -> u64;
    fn sleep(&self, duration: Duration);

    /// Virtual clocks can advance in one step. Real waits must wake on disposal.
    fn sleep_interruptible(&self, duration: Duration, _cancel: &AsyncChangeSignal) {
        self.sleep(duration);
    }
}

/// Standard wall-clock timing implementation backed by [`Instant`] and `std::thread::sleep`.
#[derive(Debug)]
pub struct StdTiming {
    origin: Instant,
}

impl Default for StdTiming {
    fn default() -> Self {
        Self::new()
    }
}

impl StdTiming {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl DeviceTiming for StdTiming {
    fn now_ms(&self) -> u64 {
        self.origin.elapsed().as_millis().min(u64::MAX as u128) as u64
    }

    fn sleep(&self, duration: Duration) {
        if !duration.is_zero() {
            std::thread::sleep(duration);
        }
    }

    fn sleep_interruptible(&self, duration: Duration, cancel: &AsyncChangeSignal) {
        // The signal is pulsed once, so a close just before the wait also wakes it.
        cancel.wait_since(0, duration);
    }
}

pub fn default_timing() -> Arc<dyn DeviceTiming> {
    static TIMING: OnceLock<Arc<dyn DeviceTiming>> = OnceLock::new();
    Arc::clone(TIMING.get_or_init(|| Arc::new(StdTiming::new())))
}

/// Separate serialization gate for EC WMI calls so 195 ms lightbar commit sequences
/// do not stall ENEK/KYD100 HID frames on [`transport_gate`].
pub fn ec_transport_gate() -> &'static Mutex<()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(()))
}

// Native calls can outlive their caller's deadline. Never queue another caller
// behind a wedged device, or resume a partially mutated session after a panic.
fn try_state<T>(state: &Mutex<T>) -> Result<MutexGuard<'_, T>, LightingDeviceError> {
    state.try_lock().map_err(|err| match err {
        TryLockError::WouldBlock => {
            LightingDeviceError::Busy("Lighting transaction in progress.".into())
        }
        TryLockError::Poisoned(_) => {
            LightingDeviceError::Io("Lighting session interrupted. Reopen the device.".into())
        }
    })
}

// Shared gates protect ordering only. A poisoned unit value has no mutable
// state to recover. Allow short, normal HID/EC transactions to finish, with
// a bounded sleeping backoff for contention across devices.
fn enter_gate(gate: &Mutex<()>) -> Result<MutexGuard<'_, ()>, LightingDeviceError> {
    for delay in [0, 1, 2, 4, 8, 16] {
        if delay != 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        match gate.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::Poisoned(err)) => {
                gate.clear_poison();
                return Ok(err.into_inner());
            }
            Err(TryLockError::WouldBlock) => {}
        }
    }
    Err(LightingDeviceError::Busy(
        "Shared lighting transport in use.".into(),
    ))
}

#[derive(Default)]
struct DeviceCancellation {
    closed: AtomicBool,
    wake: AsyncChangeSignal,
}

impl DeviceCancellation {
    fn cancel(&self) -> bool {
        if self.closed.swap(true, Ordering::AcqRel) {
            return false;
        }
        self.wake.pulse();
        true
    }

    fn check(&self) -> Result<(), LightingDeviceError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(LightingDeviceError::Closed("Lighting device"));
        }
        Ok(())
    }

    fn wait(&self, timing: &dyn DeviceTiming, ms: u64) -> Result<(), LightingDeviceError> {
        self.check()?;
        timing.sleep_interruptible(Duration::from_millis(ms), &self.wake);
        self.check()
    }

    fn pace(
        &self,
        timing: &dyn DeviceTiming,
        started_ms: u64,
        ms: u64,
    ) -> Result<(), LightingDeviceError> {
        // A late native return still owns the session. Stop here before adding
        // another delay or sending the rest of a stale sequence.
        let deadline =
            started_ms.saturating_add(TransportHealthThresholds::default().stall_after_ms);
        let remaining = deadline.saturating_sub(timing.now_ms());
        if remaining > 0 {
            if ms > 0 {
                self.wait(timing, ms.min(remaining))?;
            } else {
                self.check()?;
            }
            if remaining >= ms && timing.now_ms() < deadline {
                return Ok(());
            }
        }
        Err(LightingDeviceError::Busy(
            "Lighting transport stalled.".into(),
        ))
    }
}

/// Closing a session revokes new access immediately. If the handle is still in
/// use it remains owned by that call until the device can safely drop it.
struct DeviceState<T> {
    value: Mutex<T>,
    cancellation: DeviceCancellation,
}

impl<T> DeviceState<T> {
    fn new(value: T) -> Self {
        Self {
            value: Mutex::new(value),
            cancellation: DeviceCancellation::default(),
        }
    }

    fn acquire(&self) -> Result<MutexGuard<'_, T>, LightingDeviceError> {
        let guard = try_state(&self.value)?;
        self.cancellation.check()?;
        Ok(guard)
    }

    fn close(&self) -> Option<MutexGuard<'_, T>> {
        if !self.cancellation.cancel() {
            return None;
        }
        self.value.try_lock().ok()
    }
}

/// Computes uppercase hex SHA-256 prefix matching C# `LightingSinkHelpers.StableId`.
pub fn stable_id_hex16(text: &str) -> String {
    let digest = sha256_bytes(text.as_bytes());
    hex_upper(&digest[..8])
}

/// Computes uppercase 12-hex-char SHA-256 prefix of lowercased path matching `AcerHidLightingDevice`.
pub fn hid_path_hash12(path: &str) -> String {
    let digest = sha256_bytes(path.to_ascii_lowercase().as_bytes());
    hex_upper(&digest[..6])
}

fn hex_upper(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0x0F) as usize] as char);
    }
    out
}

fn check_color_hex(value: &str) -> Result<(), LightingDeviceError> {
    if value.len() != 7
        || !value.starts_with('#')
        || !value.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
    {
        return Err(LightingDeviceError::InvalidArgument(
            "Lighting colors must be #RRGGBB.".into(),
        ));
    }
    Ok(())
}

fn parse_color_hex(value: &str) -> Result<LightingRgb, LightingDeviceError> {
    check_color_hex(value)?;
    rgb_parse_hex(value).ok_or_else(|| {
        LightingDeviceError::InvalidArgument("Lighting colors must be #RRGGBB.".into())
    })
}

fn unpack_bbggrr(packed: u32) -> (u8, u8, u8) {
    (packed as u8, (packed >> 8) as u8, (packed >> 16) as u8)
}

fn scale_range(percent: i32, minimum: i32, maximum: i32) -> i32 {
    LightingModeInfo::native_speed(percent, minimum, maximum)
}

fn resolve_animation_speed(
    settings: &DeviceLightingConfig,
    minimum: i32,
    maximum: i32,
) -> Result<i32, LightingDeviceError> {
    match settings.animation_speed_level {
        None => Ok(LightingModeInfo::native_speed(
            settings.speed as i32,
            minimum,
            maximum,
        )),
        Some(level) if level >= minimum && level <= maximum => Ok(level),
        Some(level) => Err(LightingDeviceError::InvalidArgument(format!(
            "AnimationSpeedLevel {level} out of range {minimum}..={maximum}"
        ))),
    }
}

fn resolve_mode_direction(mode: &LightingModeInfo, selected: Option<i32>) -> i32 {
    let dirs = LightingModeInfo::directions_for_flags(mode.direction_flags);
    if let Some(value) = selected
        && dirs.iter().any(|&(v, _)| v == value)
    {
        return value;
    }
    if dirs.iter().any(|&(v, _)| v == mode.default_direction) {
        return mode.default_direction;
    }
    dirs.first().map_or(mode.default_direction, |&(v, _)| v)
}

fn color_for_led(
    settings: &DeviceLightingConfig,
    index: i32,
) -> Result<LightingRgb, LightingDeviceError> {
    if settings.mode == ModeKeyLighting::FOLLOW_OPERATING_MODE && !settings.led_colors.is_empty() {
        if let Some(hex) = settings.led_colors.get(&index) {
            return parse_color_hex(hex);
        }
        if let Some(hex) = settings.led_colors.get(&(index % 4)) {
            return parse_color_hex(hex);
        }
    }
    if settings.individual_colors
        && let Some(hex) = settings.led_colors.get(&index)
    {
        return parse_color_hex(hex);
    }
    parse_color_hex(&settings.color_hex)
}

/// Validates a [`DeviceLightingConfig`] matching `OemLightingController.Validate`.
pub fn validate_device_lighting_config(
    settings: &DeviceLightingConfig,
) -> Result<(), LightingDeviceError> {
    if let Some(level) = settings.animation_speed_level
        && !(0..=65_535).contains(&level)
    {
        return Err(LightingDeviceError::InvalidArgument(
            "AnimationSpeedLevel out of range 0..=65535.".into(),
        ));
    }
    if let Some(dir) = settings.direction
        && !(0..=5).contains(&dir)
    {
        return Err(LightingDeviceError::InvalidArgument(
            "Direction out of range 0..=5.".into(),
        ));
    }
    if settings.brightness > 100 || settings.speed > 100 || settings.led_colors.len() > 1024 {
        return Err(LightingDeviceError::InvalidArgument(
            "Invalid lighting level or color count.".into(),
        ));
    }
    check_color_hex(&settings.color_hex)?;
    check_color_hex(&settings.secondary_color_hex)?;
    check_color_hex(&settings.third_color_hex)?;
    check_color_hex(&settings.fourth_color_hex)?;
    for (&key, hex) in &settings.led_colors {
        if !(0..=4095).contains(&key) {
            return Err(LightingDeviceError::InvalidArgument(
                "LED index out of range 0..=4095.".into(),
            ));
        }
        check_color_hex(hex)?;
    }
    Ok(())
}

/// Validates a power-mode color override map matching `OemLightingController.ValidatePowerModeColors`.
pub fn validate_power_mode_colors(
    power_mode_colors: &BTreeMap<String, String>,
) -> Result<(), LightingDeviceError> {
    if power_mode_colors.len() > 32 {
        return Err(LightingDeviceError::InvalidArgument(
            "Too many power-mode colors.".into(),
        ));
    }
    for (key, hex) in power_mode_colors {
        if key.trim().is_empty() || key.len() > 8 {
            return Err(LightingDeviceError::InvalidArgument(
                "Invalid power-mode color key.".into(),
            ));
        }
        check_color_hex(hex)?;
    }
    Ok(())
}

/// Resolves a follow-mode profile to the operating mode's shared palette color,
/// matching `ModeKeyLighting.ResolveForApply` but keeping the device's own brightness,
/// which brightness hotkeys update. Other profiles are returned unchanged.
pub fn resolve_follow_mode_for_apply(
    settings: &DeviceLightingConfig,
    power_mode: u8,
    shared_colors: &BTreeMap<String, String>,
) -> DeviceLightingConfig {
    if !settings.enabled
        || settings.software_effect_id.as_deref().is_some_and(|id| !id.is_empty())
        || !ModeKeyLighting::is_follow_mode(settings.mode)
    {
        return settings.clone();
    }
    let shared: HashMap<String, String> = shared_colors
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let color = ModeKeyLighting::shared_color_for(Some(&shared), power_mode);
    DeviceLightingConfig {
        mode: ModeKeyLighting::FOLLOW_OPERATING_MODE,
        color_hex: color.clone(),
        individual_colors: false,
        random_colors: false,
        led_colors: (0..4).map(|i| (i, color.clone())).collect(),
        ..settings.clone()
    }
}

/// Builds the Darfon USB Cover Logo mode list matching `OemLightingController.BuildDarfonCoverLogoModes`.
pub fn build_darfon_cover_logo_modes() -> Vec<LightingModeInfo> {
    vec![
        LightingModeInfo {
            value: ModeKeyLighting::FOLLOW_OPERATING_MODE,
            name: "Mode".into(),
            supports_speed: false,
            supports_color: true,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 9,
            direction_flags: 0,
            default_direction: 0,
        },
        LightingModeInfo {
            value: DarfonCoverLogoProtocol::MODE_STATIC as i32,
            name: "Static".into(),
            supports_speed: false,
            supports_color: true,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 9,
            direction_flags: 0,
            default_direction: 0,
        },
        LightingModeInfo {
            value: DarfonCoverLogoProtocol::MODE_WAVE as i32,
            name: "Wave".into(),
            supports_speed: false,
            supports_color: false,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 9,
            direction_flags: 0x02,
            default_direction: 0,
        },
        LightingModeInfo {
            value: DarfonCoverLogoProtocol::MODE_NEON as i32,
            name: "Neon".into(),
            supports_speed: false,
            supports_color: false,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 9,
            direction_flags: 0,
            default_direction: 0,
        },
    ]
}

/// Builds the EC base/cover logo mode list matching `OemLightingController.BuildEcLogoModes`.
pub fn build_ec_logo_modes() -> Vec<LightingModeInfo> {
    vec![
        LightingModeInfo {
            value: ModeKeyLighting::FOLLOW_OPERATING_MODE,
            name: "Mode".into(),
            supports_speed: false,
            supports_color: true,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 9,
            direction_flags: 0,
            default_direction: 0,
        },
        LightingModeInfo {
            value: 1,
            name: "Static".into(),
            supports_speed: false,
            supports_color: true,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 9,
            direction_flags: 0,
            default_direction: 0,
        },
        LightingModeInfo {
            value: 3,
            name: "Breathing".into(),
            supports_speed: true,
            supports_color: true,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 9,
            direction_flags: 0,
            default_direction: 0,
        },
        LightingModeInfo {
            value: 4,
            name: "Neon".into(),
            supports_speed: true,
            supports_color: false,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 9,
            direction_flags: 0,
            default_direction: 0,
        },
    ]
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() {
        return true;
    }
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

fn dedup_paths_ci(paths: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(paths.len());
    for p in paths {
        if seen.insert(p.to_ascii_lowercase()) {
            out.push(p.clone());
        }
    }
    out
}

fn is_windows_exclusive_hid_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with("\\kbd") || lower.ends_with("\\mou")
}

// ── Pluggable Transport Traits ────────────────────────────────────────────────

/// Byte-report HID handle abstraction (feature + output reports).
pub trait HidReportTransport: Send + fmt::Debug {
    fn path(&self) -> &str;
    fn get_feature(&mut self, report: &mut [u8]) -> Result<(), LightingDeviceError>;
    fn set_feature(&mut self, report: &[u8]) -> Result<(), LightingDeviceError>;
    fn write_output(&mut self, report: &[u8]) -> Result<usize, LightingDeviceError>;
    fn is_closed(&self) -> bool {
        false
    }
    fn close(&mut self) {}
}

/// Parsed descriptor metadata for one HID collection (read-only probe; zero writes).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HidCollectionMetadata {
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub usage: u16,
    pub usage_page: u16,
    pub input_report_len: usize,
    pub output_report_len: usize,
    pub feature_report_len: usize,
    pub has_report_a1: bool,
    pub has_report_a4: bool,
    /// Map of `report_id -> (usage -> field_byte_width)` for non-range 1..=4 byte feature values.
    pub feature_value_widths: BTreeMap<u8, HashMap<u16, usize>>,
}

/// Pluggable HID enumeration & open factory (production: [`Win32HidTransportOpener`]).
pub trait HidTransportOpener: Send + Sync + fmt::Debug {
    fn enumerate_paths(&self) -> Result<Vec<String>, LightingDeviceError>;
    fn inspect_collection(
        &self,
        path: &str,
    ) -> Result<Option<HidCollectionMetadata>, LightingDeviceError>;
    /// Opens a HID collection for feature/output access (`writable = false` allows metadata-only opens).
    fn open_collection(
        &self,
        path: &str,
        writable: bool,
    ) -> Result<Box<dyn HidReportTransport>, LightingDeviceError>;
    /// Attempts to acquire a named cross-process vendor mutex (e.g. `Global\ECHIDFeatureVID_04F2&PID_XXXX`).
    /// Returns `Ok(Some(guard))` if acquired, `Ok(None)` if the mutex does not exist, or `Err(Busy)` on timeout.
    ///
    /// The guard is intentionally not required to be `Send` because Win32 mutexes are thread-owned
    /// and must be released on the acquiring thread.
    fn acquire_vendor_mutex(
        &self,
        _name: &str,
        _timeout: Duration,
    ) -> Result<Option<Box<dyn std::any::Any>>, LightingDeviceError> {
        Ok(None)
    }
}

/// One connected message-mode named-pipe session.
pub trait PipeSession: Send + fmt::Debug {
    fn write_all(&mut self, data: &[u8]) -> Result<(), LightingDeviceError>;
    /// Reads up to `buf.len()` bytes, returning `(bytes_read, is_message_complete)`.
    fn read_chunk(&mut self, buf: &mut [u8]) -> Result<(usize, bool), LightingDeviceError>;
}

/// Abstract named-pipe connector & service-status probe.
/// Left behind a trait boundary because `Win32_System_Pipes` is not enabled in
/// `preysense-platform/Cargo.toml`.
pub trait PipeTransport: Send + Sync + fmt::Debug {
    fn connect(
        &self,
        pipe_name: &str,
        timeout: Duration,
    ) -> Result<Box<dyn PipeSession>, LightingDeviceError>;
    /// Read-only check returning whether the named Windows service is currently running.
    fn is_service_running(&self, service_name: &str) -> bool;
}

/// Physical-memory byte access trait for PT314-51s / PHN16-72 PSEE register `0xFE0B0803`.
/// Left behind a trait boundary because the driver lives in sibling crate `preysense-driver`.
pub trait PhysicalMemoryByteAccess: Send + Sync + fmt::Debug {
    fn read_physical_byte(&self, physical_address: u64) -> Option<u8>;
    fn write_physical_byte(&self, physical_address: u64, value: u8) -> bool;
}

/// Typed `gmInput` payload passed to `AcerGamingFunction` WMI methods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EcWmiPayload {
    Bytes(Vec<u8>),
    U32(u32),
    U64(u64),
}

impl EcWmiPayload {
    fn format_for_error(&self) -> String {
        match self {
            Self::Bytes(b) => hex_upper(b),
            Self::U32(v) => format!("0x{v:08X}"),
            Self::U64(v) => format!("0x{v:016X}"),
        }
    }
}

/// Pluggable WMI invocation backend for [`AcerEcLightingDevice`].
pub trait EcWmiTransport: Send + Sync + fmt::Debug {
    /// Invokes a WMI method with `gmInput = input`, returning raw `gmOutput` as `u64`.
    fn invoke(&self, method: &str, input: EcWmiPayload) -> Result<u64, LightingDeviceError>;
    /// Invokes `GetGamingKBBacklight` (optionally passing `slot` when `Some`).
    fn get_backlight(&self, slot: Option<u32>) -> Result<Option<Vec<u8>>, LightingDeviceError>;
    /// Invokes `GetGamingSysInfo(query)` warmup (best-effort).
    fn invoke_sys_info(&self, query: u32) -> Result<(), LightingDeviceError>;
    /// Invokes `GetGamingLEDBehavior` / `GetGamingLEDColor` returning `gmOutput >> 8` when status byte is 0.
    fn read_logo(&self, method: &str) -> Result<Option<u64>, LightingDeviceError>;
}

/// Adapter connecting `preysense_platform::wmi::WmiSession` to [`EcWmiTransport`].
pub struct WmiSessionEcTransport<S> {
    object_path: String,
    session: Mutex<S>,
}

impl<S> fmt::Debug for WmiSessionEcTransport<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WmiSessionEcTransport")
            .field("object_path", &self.object_path)
            .finish_non_exhaustive()
    }
}

impl<S> WmiSessionEcTransport<S> {
    pub fn new(object_path: impl Into<String>, session: S) -> Self {
        Self {
            object_path: object_path.into(),
            session: Mutex::new(session),
        }
    }
}

impl<S> EcWmiTransport for WmiSessionEcTransport<S>
where
    S: preysense_platform::wmi::WmiSession + Send,
{
    fn invoke(&self, method: &str, input: EcWmiPayload) -> Result<u64, LightingDeviceError> {
        use preysense_platform::wmi::WmiValue;

        let formatted = input.format_for_error();
        let wmi_val = match input {
            EcWmiPayload::Bytes(b) => WmiValue::ByteArray(b),
            EcWmiPayload::U32(v) => WmiValue::U32(v),
            EcWmiPayload::U64(v) => WmiValue::U64(v),
        };
        let mut session = try_state(&self.session)?;
        let out = session
            .exec_method(&self.object_path, method, &[("gmInput", wmi_val)])
            .map_err(|e| LightingDeviceError::Io(format!("Acer EC {method}: {e}")))?;
        let raw = out.get_u64("gmOutput").ok_or_else(|| {
            LightingDeviceError::Protocol(format!(
                "Acer EC {method} returned no readable gmOutput for gmInput={formatted}."
            ))
        })?;
        Ok(raw)
    }

    fn get_backlight(&self, slot: Option<u32>) -> Result<Option<Vec<u8>>, LightingDeviceError> {
        use preysense_platform::wmi::WmiValue;

        let mut session = try_state(&self.session)?;
        let input = slot.map(|s| ("gmInput", WmiValue::U32(s)));
        let Ok(out) =
            session.exec_method(&self.object_path, "GetGamingKBBacklight", input.as_slice())
        else {
            return Ok(None);
        };
        let status = out.get_u64("gmReturn").unwrap_or(1);
        if status != 0 {
            return Ok(None);
        }
        Ok(out.get_bytes("gmOutput").map(|b| b.to_vec()))
    }

    fn invoke_sys_info(&self, query: u32) -> Result<(), LightingDeviceError> {
        use preysense_platform::wmi::WmiValue;

        let mut session = try_state(&self.session)?;
        let _ = session.exec_method(
            &self.object_path,
            "GetGamingSysInfo",
            &[("gmInput", WmiValue::U32(query))],
        );
        Ok(())
    }

    fn read_logo(&self, method: &str) -> Result<Option<u64>, LightingDeviceError> {
        use preysense_platform::wmi::WmiValue;

        let mut session = try_state(&self.session)?;
        let Ok(out) =
            session.exec_method(&self.object_path, method, &[("gmInput", WmiValue::U32(1))])
        else {
            return Ok(None);
        };
        let Some(value) = out.get_u64("gmOutput") else {
            return Ok(None);
        };
        Ok(((value & 0xFF) == 0).then_some(value >> 8))
    }
}

/// WMI CIM parameter type subset used for `AcerGamingFunction` schema resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EcWmiCimType {
    UInt8,
    UInt32,
    UInt64,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EcWmiMethodSignature {
    pub input_type: Option<EcWmiCimType>,
    pub input_is_array: bool,
    pub output_type: Option<EcWmiCimType>,
    pub output_is_array: bool,
    pub has_return_status: bool,
}

impl EcWmiMethodSignature {
    pub const fn has_input(self) -> bool {
        self.input_type.is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EcWmiSchema {
    pub led_mask_as_u64: bool,
    pub zone_color_as_u32: bool,
    pub get_backlight_takes_input: bool,
    pub supports_get_gaming_sys_info: bool,
}

impl Default for EcWmiSchema {
    fn default() -> Self {
        Self {
            led_mask_as_u64: false,
            zone_color_as_u32: false,
            get_backlight_takes_input: true,
            supports_get_gaming_sys_info: false,
        }
    }
}

/// Read-only snapshot gathered during EC lighting discovery.
#[derive(Debug, Clone)]
pub struct EcDiscoverySnapshot {
    pub smbios_tables: Vec<u8>,
    pub product_name: Option<String>,
    pub board_product: Option<String>,
    pub signatures: BTreeMap<String, EcWmiMethodSignature>,
    /// `Ok((gm_return, gm_output))` from `GetGamingLED(0x10)`.
    pub lightbar_capability_reply: Option<(u8, Vec<u8>)>,
    pub logo_behavior_present: bool,
    pub logo_color_present: bool,
    pub transport: Arc<dyn EcWmiTransport>,
    pub physical_memory: Option<Arc<dyn PhysicalMemoryByteAccess>>,
}

/// Pluggable read-only discovery source for [`AcerEcLightingDevice`].
pub trait EcDiscoverySource: Send + Sync + fmt::Debug {
    fn probe(&self) -> Result<Option<EcDiscoverySnapshot>, LightingDeviceError>;
}

// ── 1. AcerLightingPipeClient ─────────────────────────────────────────────────

/// Capabilities returned by `AcerLightingService_NamedPipe` (never inferred geometry).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcerPipeDeviceInfo {
    pub index: usize,
    pub name: String,
    pub device_type: i32,
    pub active_mode: i32,
    pub brightness: i32,
    pub modes: Vec<AcerPipeModeInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcerPipeModeInfo {
    pub name: String,
    pub value: i32,
    pub flags: u32,
    pub speed_min: i32,
    pub speed_max: i32,
    pub brightness_min: i32,
    pub brightness_max: i32,
    pub colors_min: i32,
    pub colors_max: i32,
    pub speed: i32,
    pub brightness: i32,
    pub direction: i32,
    pub color_mode: i32,
    pub packed_color: u32,
}

/// Client for the installed Acer lighting service named pipe. Never starts the service.
/// Reuses [`AcerLightingPipeProtocol`] for request/response framing.
#[derive(Debug)]
pub struct AcerLightingPipeClient {
    transport: Arc<dyn PipeTransport>,
    timeout: Duration,
    transactions: [Mutex<()>; Self::MAX_DEVICES],
}

impl AcerLightingPipeClient {
    const MAX_DEVICES: usize = 64;

    // Hold one endpoint through identity readback and the complete mode/LED
    // update. Other endpoints use independent connections to the service.
    fn transaction(&self, index: usize) -> Result<MutexGuard<'_, ()>, LightingDeviceError> {
        let gate = self.transactions.get(index).ok_or_else(|| {
            LightingDeviceError::InvalidArgument("Invalid lighting service index.".into())
        })?;
        try_state(gate)
    }

    pub fn new(
        transport: Arc<dyn PipeTransport>,
        timeout: Option<Duration>,
    ) -> Result<Self, LightingDeviceError> {
        let timeout = timeout.unwrap_or(DEFAULT_PIPE_TIMEOUT);
        if !(1..=i32::MAX as u128).contains(&timeout.as_millis()) {
            return Err(LightingDeviceError::InvalidArgument(
                "pipe timeout must be positive and fit in i32 ms".into(),
            ));
        }
        Ok(Self {
            transport,
            timeout,
            transactions: [const { Mutex::new(()) }; Self::MAX_DEVICES],
        })
    }

    pub fn is_service_running(&self) -> bool {
        self.transport
            .is_service_running(ACER_LIGHTING_SERVICE_NAME)
    }

    pub fn get_device_count(&self) -> Result<usize, LightingDeviceError> {
        let response = self.request(0, &[])?;
        if response.len() != 1 || response[0].len() != 4 {
            return Err(LightingDeviceError::Protocol(
                "Unexpected Acer device count response.".into(),
            ));
        }
        let count = read_i32_block(&response[0])?;
        if count < 0 {
            return Err(LightingDeviceError::Io(
                "Acer lighting controllers are not ready.".into(),
            ));
        }
        Ok(count as usize)
    }

    pub fn get_device_leds(&self, device_index: usize) -> Result<Vec<u32>, LightingDeviceError> {
        let idx = i32::try_from(device_index).map_err(|_| {
            LightingDeviceError::InvalidArgument("device_index exceeds i32::MAX".into())
        })?;
        let response = self.request(6, &[&idx.to_le_bytes()])?;
        if response.len() == 1 && read_i32_block(&response[0])? < 0 {
            return Err(LightingDeviceError::Io(
                "Acer lighting controller LEDs are unavailable.".into(),
            ));
        }
        if response.len() != 2 || response[0].len() != 4 {
            return Err(LightingDeviceError::Protocol(
                "Unexpected Acer LED response.".into(),
            ));
        }
        let count = read_i32_block(&response[0])?;
        let max_count = (AcerLightingPipeProtocol::MAXIMUM_MESSAGE_BYTES / 4) as i32;
        if count < 0 || count > max_count || response[1].len() != (count as usize) * 4 {
            return Err(LightingDeviceError::Protocol(
                "Invalid Acer LED count or payload length.".into(),
            ));
        }
        let mut colors = Vec::with_capacity(count as usize);
        for chunk in response[1].as_chunks::<4>().0 {
            colors.push(u32::from_le_bytes(*chunk));
        }
        Ok(colors)
    }

    pub fn get_device_info(
        &self,
        device_index: usize,
    ) -> Result<AcerPipeDeviceInfo, LightingDeviceError> {
        let idx = i32::try_from(device_index).map_err(|_| {
            LightingDeviceError::InvalidArgument("device_index exceeds i32::MAX".into())
        })?;
        let response = self.request(1, &[&idx.to_le_bytes()])?;
        Self::decode_device_info(device_index, &response)
    }

    pub fn set_device_mode(
        &self,
        device_index: usize,
        mode_value: i32,
        packed_color: u32,
        speed: i32,
        brightness: i32,
        direction: i32,
    ) -> Result<(), LightingDeviceError> {
        let idx = i32::try_from(device_index).map_err(|_| {
            LightingDeviceError::InvalidArgument("device_index exceeds i32::MAX".into())
        })?;
        let b_idx = idx.to_le_bytes();
        let b_mode = mode_value.to_le_bytes();
        let b_color = packed_color.to_le_bytes();
        let b_speed = speed.to_le_bytes();
        let b_bri = brightness.to_le_bytes();
        let b_dir = direction.to_le_bytes();
        let response = self.request(2, &[&b_idx, &b_mode, &b_color, &b_speed, &b_bri, &b_dir])?;
        require_pipe_write_success(&response)
    }

    /// Sends packed `0x00BBGGRR` LED colors (high byte masked off).
    pub fn set_device_leds(
        &self,
        device_index: usize,
        packed_colors: &[u32],
    ) -> Result<(), LightingDeviceError> {
        let idx = i32::try_from(device_index).map_err(|_| {
            LightingDeviceError::InvalidArgument("device_index exceeds i32::MAX".into())
        })?;
        let max_leds = (AcerLightingPipeProtocol::MAXIMUM_MESSAGE_BYTES - 23) / 4;
        if packed_colors.len() > max_leds {
            return Err(LightingDeviceError::InvalidArgument(
                "LED count exceeds maximum Acer pipe message size.".into(),
            ));
        }
        let mut bytes = Vec::with_capacity(packed_colors.len() * 4);
        for &c in packed_colors {
            bytes.extend_from_slice(&(c & 0x00FF_FFFF).to_le_bytes());
        }
        let b_idx = idx.to_le_bytes();
        let b_len = (packed_colors.len() as i32).to_le_bytes();
        let response = self.request(3, &[&b_idx, &b_len, &bytes])?;
        require_pipe_write_success(&response)
    }

    /// Decodes command `1` (`GetDeviceInfo`) response blocks matching `AcerLightingPipeClient.cs`.
    pub fn decode_device_info(
        index: usize,
        blocks: &[Vec<u8>],
    ) -> Result<AcerPipeDeviceInfo, LightingDeviceError> {
        if blocks.len() == 1 && read_i32_block(&blocks[0])? < 0 {
            return Err(LightingDeviceError::Io(
                "Acer lighting controller is unavailable.".into(),
            ));
        }
        if !matches!(blocks.len(), 6 | 7) || blocks[1].len() != 50 {
            return Err(LightingDeviceError::Protocol(
                "Unexpected Acer device info response.".into(),
            ));
        }
        let name_len = read_i32_block(&blocks[0])?;
        if !(0..=50).contains(&name_len) {
            return Err(LightingDeviceError::Protocol(
                "Invalid Acer device name length.".into(),
            ));
        }
        let count = read_i32_block(&blocks[3])?;
        let max_modes = (AcerLightingPipeProtocol::MAXIMUM_MESSAGE_BYTES / 108) as i32;
        let expected_valid = if !(0..=max_modes).contains(&count) {
            false
        } else if count == 0 {
            blocks.len() == 6
        } else {
            blocks.len() == 7 && blocks[6].len() == (count as usize) * 108
        };
        if !expected_valid {
            return Err(LightingDeviceError::Protocol(
                "Invalid Acer mode count or payload length.".into(),
            ));
        }
        let mut modes = Vec::with_capacity(count as usize);
        for i in 0..(count as usize) {
            let mode = &blocks[6][i * 108..(i + 1) * 108];
            let mode_name_len = read_i32_le(&mode[52..56]);
            if !(0..=50).contains(&mode_name_len) {
                return Err(LightingDeviceError::Protocol(
                    "Invalid Acer mode name length.".into(),
                ));
            }
            let mut fields = [0i32; 13];
            for (fi, slot) in fields.iter_mut().enumerate() {
                let off = 56 + fi * 4;
                *slot = read_i32_le(&mode[off..off + 4]);
            }
            modes.push(AcerPipeModeInfo {
                name: String::from_utf8_lossy(&mode[..mode_name_len as usize]).into_owned(),
                value: fields[0],
                flags: fields[1] as u32,
                speed_min: fields[2],
                speed_max: fields[3],
                brightness_min: fields[4],
                brightness_max: fields[5],
                colors_min: fields[6],
                colors_max: fields[7],
                speed: fields[8],
                brightness: fields[9],
                direction: fields[10],
                color_mode: fields[11],
                packed_color: fields[12] as u32,
            });
        }
        Ok(AcerPipeDeviceInfo {
            index,
            name: String::from_utf8_lossy(&blocks[1][..name_len as usize]).into_owned(),
            device_type: read_i32_block(&blocks[2])?,
            active_mode: read_i32_block(&blocks[4])?,
            brightness: read_i32_block(&blocks[5])?,
            modes,
        })
    }

    fn request(
        &self,
        command: u16,
        arguments: &[&[u8]],
    ) -> Result<Vec<Vec<u8>>, LightingDeviceError> {
        let encoded = AcerLightingPipeProtocol::encode_request(command, arguments)
            .map_err(LightingDeviceError::Protocol)?;
        let start = Instant::now();
        let check_timeout = || {
            if start.elapsed() >= self.timeout {
                Err(LightingDeviceError::Busy(
                    "Lighting pipe request timed out.".into(),
                ))
            } else {
                Ok(())
            }
        };
        let mut session = self
            .transport
            .connect(AcerLightingPipeProtocol::PIPE_NAME, self.timeout)?;
        check_timeout()?;
        session.write_all(&encoded)?;

        let mut message = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            check_timeout()?;
            let (read, complete) = session.read_chunk(&mut chunk)?;
            check_timeout()?;
            if read == 0 {
                return Err(LightingDeviceError::Io(
                    "Acer lighting service closed the pipe.".into(),
                ));
            }
            if read > chunk.len() {
                return Err(LightingDeviceError::Io(
                    "Acer lighting service pipe read exceeded buffer length.".into(),
                ));
            }
            let new_len = message.len().saturating_add(read);
            if new_len > AcerLightingPipeProtocol::MAXIMUM_MESSAGE_BYTES {
                return Err(LightingDeviceError::Protocol(
                    "Acer lighting response exceeds the message limit.".into(),
                ));
            }
            message.extend_from_slice(&chunk[..read]);
            if complete {
                break;
            }
        }
        AcerLightingPipeProtocol::decode_response(&message).map_err(LightingDeviceError::Protocol)
    }
}

fn read_i32_le(slice: &[u8]) -> i32 {
    i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])
}

fn read_i32_block(block: &[u8]) -> Result<i32, LightingDeviceError> {
    if block.len() != 4 {
        return Err(LightingDeviceError::Protocol(
            "Expected an Acer 32-bit value.".into(),
        ));
    }
    Ok(read_i32_le(block))
}

fn require_pipe_write_success(response: &[Vec<u8>]) -> Result<(), LightingDeviceError> {
    if response.len() != 1 {
        return Err(LightingDeviceError::Protocol(
            "Unexpected Acer write response.".into(),
        ));
    }
    if read_i32_block(&response[0])? != 0 {
        return Err(LightingDeviceError::Rejected(
            "Acer lighting service rejected the update.".into(),
        ));
    }
    Ok(())
}

/// Thin [`LightingTransportSink`] adapter over [`AcerLightingPipeClient`] for
/// one verified controller index (verifies identity/LED count before writes).
pub struct AcerPipeLightingSink {
    client: Arc<AcerLightingPipeClient>,
    device_id: String,
    expected_name: String,
    expected_device_type: i32,
    direct_mode_value: Option<i32>,
    static_mode_value: Option<i32>,
    kind: LightingSinkKind,
    led_count: usize,
    leds_scratch: Vec<LightingRgb>,
    packed_scratch: Vec<u32>,
}

impl fmt::Debug for AcerPipeLightingSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcerPipeLightingSink")
            .field("device_id", &self.device_id)
            .field("kind", &self.kind)
            .field("led_count", &self.led_count)
            .finish()
    }
}

impl AcerPipeLightingSink {
    pub fn new(
        client: Arc<AcerLightingPipeClient>,
        info: &AcerPipeDeviceInfo,
        led_count: usize,
    ) -> Self {
        let device_id = format!(
            "acer-service:{}:{}",
            info.index,
            stable_id_hex16(&info.name)
        );
        let kind = if info.device_type == 5 {
            LightingSinkKind::ZoneKeyboard
        } else {
            LightingSinkKind::LightBar
        };
        let direct_mode_value = info
            .modes
            .iter()
            .find(|m| contains_ci(&m.name, "direct"))
            .map(|m| m.value);
        let static_mode_value = info
            .modes
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case("Static"))
            .map(|m| m.value);
        let count = led_count.max(1);
        Self {
            client,
            device_id,
            expected_name: info.name.clone(),
            expected_device_type: info.device_type,
            direct_mode_value,
            static_mode_value,
            kind,
            led_count: count,
            leds_scratch: vec![LightingRgb::BLACK; count],
            packed_scratch: vec![0u32; count],
        }
    }

    fn verify_live_index(&self, index: usize) -> Result<AcerPipeDeviceInfo, LightingDeviceError> {
        let live = self.client.get_device_info(index)?;
        let live_leds = self.client.get_device_leds(index)?;
        if live.name != self.expected_name
            || live.device_type != self.expected_device_type
            || live_leds.len() != self.led_count
        {
            return Err(LightingDeviceError::Io(
                "The lighting device changed identity or LED count.".into(),
            ));
        }
        Ok(live)
    }

    fn device_index(&self) -> Option<usize> {
        self.device_id
            .strip_prefix("acer-service:")
            .and_then(|rest| rest.split(':').next())
            .and_then(|s| s.parse::<usize>().ok())
    }
}

impl LightingTransportSink for AcerPipeLightingSink {
    fn device_id(&self) -> &str {
        &self.device_id
    }

    fn kind(&self) -> LightingSinkKind {
        self.kind
    }

    fn led_count(&self) -> usize {
        self.led_count
    }

    fn max_target_fps(&self) -> u32 {
        EC_WMI_MAX_FPS
    }

    fn supports_hardware_effects(&self) -> bool {
        true
    }

    fn apply_frame(&mut self, frame_cells: &[LightingRgb], brightness_percent: u8) -> bool {
        let Some(idx) = self.device_index() else {
            return false;
        };
        let Ok(_transaction) = self.client.transaction(idx) else {
            return false;
        };
        let Some(mode_val) = self.direct_mode_value else {
            return false;
        };
        let Ok(live) = self.verify_live_index(idx) else {
            return false;
        };
        let Some(mode) = live.modes.iter().find(|m| m.value == mode_val) else {
            return false;
        };
        FrameProjection::project_to_leds(frame_cells, self.kind, &mut self.leds_scratch);
        for (dst, &c) in self.packed_scratch.iter_mut().zip(&self.leds_scratch) {
            *dst = LightingSinkHelpers::pack_bbggrr(c);
        }
        let bri = scale_range(
            brightness_percent.min(100) as i32,
            mode.brightness_min,
            mode.brightness_max,
        );
        self.client
            .set_device_mode(idx, mode_val, 0, 0, bri, 0)
            .is_ok()
            && self
                .client
                .set_device_leds(idx, &self.packed_scratch)
                .is_ok()
    }

    fn apply_static(&mut self, led_colors: &[LightingRgb], brightness_percent: u8) -> bool {
        if led_colors.is_empty() {
            return false;
        }
        let Some(idx) = self.device_index() else {
            return false;
        };
        let Ok(_transaction) = self.client.transaction(idx) else {
            return false;
        };
        let Some(mode_val) = self.direct_mode_value.or(self.static_mode_value) else {
            return false;
        };
        let Ok(live) = self.verify_live_index(idx) else {
            return false;
        };
        let Some(mode) = live.modes.iter().find(|m| m.value == mode_val) else {
            return false;
        };
        for i in 0..self.led_count {
            let c = led_colors.get(i).copied().unwrap_or(led_colors[0]);
            self.packed_scratch[i] = LightingSinkHelpers::pack_bbggrr(c);
        }
        let bri = scale_range(
            brightness_percent.min(100) as i32,
            mode.brightness_min,
            mode.brightness_max,
        );
        if self
            .client
            .set_device_mode(idx, mode_val, self.packed_scratch[0], 0, bri, 0)
            .is_err()
        {
            return false;
        }
        if self.direct_mode_value.is_some() {
            self.client
                .set_device_leds(idx, &self.packed_scratch)
                .is_ok()
        } else {
            true
        }
    }

    fn apply_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        random_colors: bool,
    ) -> bool {
        let Some(idx) = self.device_index() else {
            return false;
        };
        let Ok(_transaction) = self.client.transaction(idx) else {
            return false;
        };
        let Ok(live) = self.verify_live_index(idx) else {
            return false;
        };
        let Some(mode) = live.modes.iter().find(|m| m.value == mode_id) else {
            return false;
        };
        let bri = scale_range(
            brightness_percent.min(100) as i32,
            mode.brightness_min,
            mode.brightness_max,
        );
        let speed = LightingModeInfo::native_speed(
            speed_percent.min(100) as i32,
            mode.speed_min,
            mode.speed_max,
        );
        let packed =
            LightingSinkHelpers::pack_bbggrr(color) | if random_colors { 0x0100_0000 } else { 0 };
        self.client
            .set_device_mode(idx, mode_id, packed, speed, bri, direction)
            .is_ok()
    }
}

// ── 2. AcerEcLightingDevice ───────────────────────────────────────────────────

/// PSEE register (`0xFE0B0803` bit 4) verification snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PseeVerificationResult {
    pub supported: bool,
    pub verified: bool,
    pub register_value: Option<u8>,
    pub summary: String,
}

#[derive(Debug)]
struct AcerEcState {
    keyboard_initialized: bool,
    psee_verified_applied: bool,
    awaiting_keyboard_write: bool,
    awaiting_visible_frame: bool,
    initial_psee_was_set: Option<bool>,
    psee_owned_by_us: bool,
    next_psee_retry_ms: u64,
    next_psee_check_ms: u64,
    last_logo_behavior: Option<u8>,
}

// A blocked WMI call may still be establishing or rolling back PSEE ownership.
// Defer only the ownership check and restoration, never a pending lighting write.
struct PendingRestore {
    state: Arc<Mutex<AcerEcState>>,
    memory: Arc<dyn PhysicalMemoryByteAccess>,
}

static PENDING_RESTORES: Mutex<Vec<PendingRestore>> = Mutex::new(Vec::new());

struct EcGate(Option<MutexGuard<'static, ()>>);

impl EcGate {
    fn enter() -> Result<Self, LightingDeviceError> {
        let mut gate = Self(Some(enter_gate(ec_transport_gate())?));
        gate.drain(false);
        Ok(gate)
    }

    fn drain(&mut self, release: bool) {
        loop {
            let mut queue = PENDING_RESTORES.lock().unwrap_or_else(|e| e.into_inner());
            let Some(request) = queue.pop() else {
                // Release under the queue lock so disposal cannot enqueue a
                // restore just after the last check but before gate release.
                if release {
                    self.0.take();
                }
                return;
            };
            drop(queue);
            let mut state = request.state.lock().unwrap_or_else(|e| e.into_inner());
            AcerEcLightingDevice::restore_owned_psee(&mut state, request.memory.as_ref());
        }
    }
}

impl Drop for EcGate {
    fn drop(&mut self) {
        self.drain(true);
    }
}

/// Direct WMI EC lighting device (keyboard zones, lightbars, base/cover logos)
/// with PSEE enable/verify/rollback and resume recovery semantics.
pub struct AcerEcLightingDevice {
    pub id: String,
    pub name: String,
    pub side_selector: i32,
    pub led_count: usize,
    capabilities: AcerEcLightingCapabilities,
    schema: EcWmiSchema,
    requires_psee_enable: bool,
    can_read_logo: bool,
    transport: Arc<dyn EcWmiTransport>,
    physical_memory: Option<Arc<dyn PhysicalMemoryByteAccess>>,
    timing: Arc<dyn DeviceTiming>,
    state: Arc<Mutex<AcerEcState>>,
    cancellation: DeviceCancellation,
    reset_pending: AtomicBool,
}

impl fmt::Debug for AcerEcLightingDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcerEcLightingDevice")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("side_selector", &self.side_selector)
            .field("led_count", &self.led_count)
            .field("requires_psee_enable", &self.requires_psee_enable)
            .finish_non_exhaustive()
    }
}

impl AcerEcLightingDevice {
    pub const BASE_LOGO_SIDE_SELECTOR: i32 = -1;
    pub const COVER_LOGO_SIDE_SELECTOR: i32 = -2;
    const FRAME_PSEE_RETRY_COOLDOWN_MS: u64 = 2000;

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        capabilities: AcerEcLightingCapabilities,
        side_selector: i32,
        led_count: usize,
        schema: EcWmiSchema,
        transport: Arc<dyn EcWmiTransport>,
        physical_memory: Option<Arc<dyn PhysicalMemoryByteAccess>>,
        requires_psee_enable: bool,
        can_read_logo: bool,
        timing: Option<Arc<dyn DeviceTiming>>,
    ) -> Result<Self, LightingDeviceError> {
        let target = match side_selector {
            Self::BASE_LOGO_SIDE_SELECTOR => "BaseLogo",
            Self::COVER_LOGO_SIDE_SELECTOR => "Logo",
            0 => "Keyboard",
            1 => "Front",
            2 => "Left",
            4 => "Right",
            8 => "Rear",
            _ => {
                return Err(LightingDeviceError::InvalidArgument(format!(
                    "Invalid EC lighting side selector {side_selector}"
                )));
            }
        };
        let id = format!("acer-ec-{}", target.to_ascii_lowercase());
        let name = match side_selector {
            Self::BASE_LOGO_SIDE_SELECTOR => "Base Logo".into(),
            Self::COVER_LOGO_SIDE_SELECTOR => "Cover Logo".into(),
            0 => format!("Keyboard ({led_count} zones)"),
            _ => format!("{target} lightbar"),
        };
        Ok(Self {
            id,
            name,
            side_selector,
            led_count,
            capabilities,
            schema,
            requires_psee_enable,
            can_read_logo,
            transport,
            physical_memory,
            timing: timing.unwrap_or_else(default_timing),
            cancellation: DeviceCancellation::default(),
            reset_pending: AtomicBool::new(false),
            state: Arc::new(Mutex::new(AcerEcState {
                keyboard_initialized: false,
                psee_verified_applied: false,
                awaiting_keyboard_write: false,
                awaiting_visible_frame: false,
                initial_psee_was_set: None,
                psee_owned_by_us: false,
                next_psee_retry_ms: 0,
                next_psee_check_ms: 0,
                last_logo_behavior: None,
            })),
        })
    }

    pub const fn is_keyboard(&self) -> bool {
        self.side_selector == 0
    }

    pub const fn is_logo(&self) -> bool {
        matches!(
            self.side_selector,
            Self::BASE_LOGO_SIDE_SELECTOR | Self::COVER_LOGO_SIDE_SELECTOR
        )
    }

    pub const fn is_base_logo(&self) -> bool {
        self.side_selector == Self::BASE_LOGO_SIDE_SELECTOR
    }

    /// Mirrors `AcerEcLightingDevice.SupportsEcLogoWmi`.
    pub fn supports_ec_logo_wmi(signatures: &BTreeMap<String, EcWmiMethodSignature>) -> bool {
        let get_sig = |name: &str| {
            signatures
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| *v)
        };
        matches!(
            get_sig("GetGamingLEDBehavior"),
            Some(s)
                if s.input_type == Some(EcWmiCimType::UInt32)
                    && !s.input_is_array
                    && s.output_type == Some(EcWmiCimType::UInt64)
                    && !s.output_is_array
        ) && matches!(
            get_sig("SetGamingLEDBehavior"),
            Some(s)
                if s.input_type == Some(EcWmiCimType::UInt64)
                    && !s.input_is_array
                    && s.output_type == Some(EcWmiCimType::UInt32)
                    && !s.output_is_array
        ) && matches!(
            get_sig("SetGamingLEDColor"),
            Some(s)
                if s.input_type == Some(EcWmiCimType::UInt64)
                    && !s.input_is_array
                    && s.output_type == Some(EcWmiCimType::UInt32)
                    && !s.output_is_array
        )
    }

    /// Mirrors `AcerEcLightingDevice.TryResolveWmiSchema`.
    pub fn try_resolve_wmi_schema(
        signatures: &BTreeMap<String, EcWmiMethodSignature>,
        capabilities: &AcerEcLightingCapabilities,
    ) -> Option<EcWmiSchema> {
        let get_sig = |name: &str| {
            signatures
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| *v)
        };
        let kb_backlight = get_sig("SetGamingKBBacklight")?;
        if kb_backlight.input_type != Some(EcWmiCimType::UInt8)
            || !kb_backlight.input_is_array
            || kb_backlight.output_type != Some(EcWmiCimType::UInt32)
            || kb_backlight.output_is_array
        {
            return None;
        }
        let rgb_kb = get_sig("SetGamingRgbKb")?;
        if rgb_kb.output_is_array {
            return None;
        }
        let zone_color_as_u32 = if rgb_kb.input_type == Some(EcWmiCimType::UInt64)
            && !rgb_kb.input_is_array
            && rgb_kb.output_type == Some(EcWmiCimType::UInt32)
        {
            false
        } else if rgb_kb.input_type == Some(EcWmiCimType::UInt32)
            && !rgb_kb.input_is_array
            && matches!(
                rgb_kb.output_type,
                Some(EcWmiCimType::UInt64 | EcWmiCimType::UInt32)
            )
        {
            true
        } else {
            return None;
        };

        let led = get_sig("SetGamingLED")?;
        if led.output_type != Some(EcWmiCimType::UInt32) || led.output_is_array {
            return None;
        }
        let led_mask_as_u64 = if led.input_type == Some(EcWmiCimType::UInt8) && led.input_is_array {
            false
        } else if led.input_type == Some(EcWmiCimType::UInt64) && !led.input_is_array {
            true
        } else {
            return None;
        };

        if (zone_color_as_u32 || led_mask_as_u64) && !capabilities.keyboard {
            return None;
        }
        let get_backlight_takes_input = get_sig("GetGamingKBBacklight")
            .map(EcWmiMethodSignature::has_input)
            .unwrap_or(true);
        let supports_get_gaming_sys_info = matches!(
            get_sig("GetGamingSysInfo"),
            Some(s)
                if s.input_type == Some(EcWmiCimType::UInt32)
                    && !s.input_is_array
                    && s.output_type == Some(EcWmiCimType::UInt64)
                    && !s.output_is_array
        );
        Some(EcWmiSchema {
            led_mask_as_u64,
            zone_color_as_u32,
            get_backlight_takes_input,
            supports_get_gaming_sys_info,
        })
    }

    /// Read-only EC lighting discovery. Never sends lighting writes.
    pub fn discover_with_source(
        source: &dyn EcDiscoverySource,
        has_hid_targets: bool,
        has_cover_logo: bool,
        timing: Option<Arc<dyn DeviceTiming>>,
    ) -> (Vec<Self>, String) {
        let (devices, diagnostic, _) =
            Self::discover_with_source_and_product(source, has_hid_targets, has_cover_logo, timing);
        (devices, diagnostic)
    }

    fn discover_with_source_and_product(
        source: &dyn EcDiscoverySource,
        has_hid_targets: bool,
        has_cover_logo: bool,
        timing: Option<Arc<dyn DeviceTiming>>,
    ) -> (Vec<Self>, String, Option<String>) {
        let timing = timing.unwrap_or_else(default_timing);
        let snapshot = match source.probe() {
            Ok(Some(s)) => s,
            Ok(None) => {
                return (
                    Vec::new(),
                    "No EC lighting declared by firmware.".into(),
                    None,
                );
            }
            Err(e) => return (Vec::new(), format!("EC lighting discovery: {e}"), None),
        };
        let discovered_product = snapshot.product_name.clone();
        let product = snapshot.product_name.as_deref();
        if AcerEcLightingProtocol::is_rgb_blocklisted_model(product) {
            return (
                Vec::new(),
                format!(
                    "{} is blocklisted from RGB lighting discovery.",
                    product.unwrap_or("Model")
                ),
                discovered_product,
            );
        }
        let caps = AcerEcLightingCapabilities::from_smbios(&snapshot.smbios_tables);
        let schema = caps.and_then(|c| {
            if c.keyboard || c.lightbars {
                Self::try_resolve_wmi_schema(&snapshot.signatures, &c)
            } else {
                None
            }
        });
        let can_probe_ec_logo =
            !has_hid_targets && Self::supports_ec_logo_wmi(&snapshot.signatures);
        if schema.is_none() && !can_probe_ec_logo {
            let msg = match caps {
                Some(c) if c.keyboard || c.lightbars => {
                    "Acer EC lighting method schema is unsupported.".into()
                }
                _ => "No EC lighting declared by firmware.".into(),
            };
            return (Vec::new(), msg, discovered_product);
        }

        let board = snapshot.board_product.as_deref();
        let requires_psee = AcerEcLightingProtocol::requires_psee_ec_enable(product, board);
        let logo_requires_psee =
            can_probe_ec_logo && AcerEcLightingProtocol::requires_logo_psee(product, board);
        let psee_mem = if requires_psee || logo_requires_psee {
            snapshot.physical_memory.clone()
        } else {
            None
        };

        let mut devices = Vec::new();
        if let (Some(c), Some(sc)) = (caps, schema)
            && c.keyboard
            && let Ok(dev) = Self::new(
                c,
                0,
                c.keyboard_zone_count,
                sc,
                Arc::clone(&snapshot.transport),
                psee_mem.clone(),
                requires_psee,
                false,
                Some(Arc::clone(&timing)),
            )
        {
            devices.push(dev);
        }

        let withhold_lightbars = AcerEcLightingProtocol::uses_legacy_lightbar_state(product);
        let mut detected_lightbars = Vec::new();
        if let (Some(c), Some(sc)) = (caps, schema)
            && c.lightbars
            && !sc.led_mask_as_u64
            && !sc.zone_color_as_u32
            && AcerEcLightingProtocol::get_led_command_length(c.major, c.minor)
                .is_ok_and(|len| len >= 12)
            && snapshot
                .signatures
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("GetGamingLED"))
                .is_some_and(|(_, s)| {
                    s.input_type == Some(EcWmiCimType::UInt32)
                        && !s.input_is_array
                        && s.output_type == Some(EcWmiCimType::UInt8)
                        && s.output_is_array
                        && s.has_return_status
                })
            && let Some((status, bytes)) = snapshot.lightbar_capability_reply.as_ref()
            && *status == 0
        {
            for side in [1, 2, 4, 8] {
                let Ok(count) = AcerEcLightingProtocol::decode_lightbar_led_count(
                    c.major, c.minor, side, *status, bytes,
                ) else {
                    continue;
                };
                if count == 0 {
                    continue;
                }
                let label = match side {
                    1 => "Front",
                    2 => "Left",
                    4 => "Right",
                    _ => "Rear",
                };
                if withhold_lightbars {
                    detected_lightbars.push(format!("{label} ({count} LEDs)"));
                } else if let Ok(dev) = Self::new(
                    c,
                    side,
                    count,
                    sc,
                    Arc::clone(&snapshot.transport),
                    None,
                    false,
                    false,
                    Some(Arc::clone(&timing)),
                ) {
                    devices.push(dev);
                }
            }
        }

        let has_get_color = snapshot
            .signatures
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("GetGamingLEDColor"))
            .is_some_and(|(_, s)| {
                s.input_type == Some(EcWmiCimType::UInt32)
                    && !s.input_is_array
                    && s.output_type == Some(EcWmiCimType::UInt64)
                    && !s.output_is_array
            });
        if can_probe_ec_logo
            && snapshot.logo_behavior_present
            && (!has_get_color || snapshot.logo_color_present)
        {
            let is_base = has_cover_logo || AcerEcLightingProtocol::is_base_logo_model(product);
            let logo_caps = caps.unwrap_or(AcerEcLightingCapabilities {
                major: 0,
                minor: 0,
                keyboard: false,
                lightbars: false,
                keyboard_zone_count: 0,
            });
            if let Ok(dev) = Self::new(
                logo_caps,
                if is_base {
                    Self::BASE_LOGO_SIDE_SELECTOR
                } else {
                    Self::COVER_LOGO_SIDE_SELECTOR
                },
                1,
                schema.unwrap_or_default(),
                Arc::clone(&snapshot.transport),
                psee_mem,
                logo_requires_psee,
                logo_requires_psee && has_get_color,
                Some(Arc::clone(&timing)),
            ) {
                devices.push(dev);
            }
        }

        let mut diagnostic = if devices.is_empty() {
            "No supported EC lighting targets confirmed.".to_string()
        } else if let Some(c) = caps {
            format!(
                "Confirmed {} EC lighting target(s), Acer SMBIOS {}.{}.",
                devices.len(),
                c.major,
                c.minor
            )
        } else {
            format!("Confirmed {} EC lighting target(s).", devices.len())
        };
        if withhold_lightbars && caps.is_some_and(|c| c.lightbars) {
            let extra = if detected_lightbars.is_empty() {
                String::new()
            } else {
                format!(
                    " The current per-side decoder reported {} from GetGamingLED.",
                    detected_lightbars.join(", ")
                )
            };
            diagnostic.push_str(&format!(
                " {} uses a legacy SetGamingLED lightbar state. Lightbar writes are unqualified.{extra}",
                product.unwrap_or("Unknown")
            ));
        }
        (devices, diagnostic, discovered_product)
    }

    /// Multi-round color commit (`0x00BBGGRR`, exactly `led_count` entries).
    pub fn apply_colors(&self, colors: &[u32], brightness: u8) -> Result<(), LightingDeviceError> {
        self.apply_colors_core(colors, brightness, true, false)
            .map(|_| ())
    }

    /// Single-round animation frame update without 3×65 ms lightbar commit sleeps.
    pub fn apply_frame_colors(
        &self,
        colors: &[u32],
        brightness: u8,
    ) -> Result<(), LightingDeviceError> {
        self.apply_colors_core(colors, brightness, false, false)
            .map(|_| ())
    }

    fn apply_colors_core(
        &self,
        colors: &[u32],
        brightness: u8,
        commit_multiple_rounds: bool,
        verify_visible: bool,
    ) -> Result<bool, LightingDeviceError> {
        if colors.len() != self.led_count {
            return Err(LightingDeviceError::InvalidArgument(
                "Supply exactly one color per confirmed zone or LED.".into(),
            ));
        }
        let _gate = EcGate::enter()?;
        let mut st = self.acquire_state()?;

        if self.is_keyboard() {
            let was_owned = st.psee_owned_by_us;
            let was_awaiting_write = st.awaiting_keyboard_write;
            let was_awaiting_visible = st.awaiting_visible_frame;
            let result = (|| -> Result<bool, LightingDeviceError> {
                let visible = brightness > 0 && colors.iter().any(|&c| c != 0);
                let now_ms = self.timing.now_ms();
                let periodic_check_due = self.requires_psee_enable
                    && visible
                    && !commit_multiple_rounds
                    && now_ms >= st.next_psee_check_ms;
                let should_verify_visible =
                    (st.awaiting_visible_frame || verify_visible || periodic_check_due) && visible;
                if should_verify_visible && self.requires_psee_enable {
                    // Do not trust a cached true across wake resets, power toggles,
                    // effect switches, or firmware dropping PSEE bit 4 after wake.
                    st.psee_verified_applied = false;
                }
                let allow_immediate_retry = commit_multiple_rounds
                    || (st.awaiting_visible_frame && visible)
                    || (verify_visible && visible && now_ms >= st.next_psee_retry_ms);
                self.ensure_keyboard_ready_locked(&mut st, allow_immediate_retry);
                let mask_payload = encode_kb_led_mask_payload(
                    self.capabilities.major,
                    self.capabilities.minor,
                    colors,
                    self.schema.led_mask_as_u64,
                )?;
                let bri_pkt = AcerEcLightingProtocol::create_keyboard_brightness(brightness);

                self.write_keyboard_zones(&mask_payload, &bri_pkt, colors)?;
                let psee_verified = if self.requires_psee_enable
                    && (commit_multiple_rounds || should_verify_visible)
                {
                    let reenabled = self.verify_psee_after_wmi_write_locked(&mut st);
                    let verified = if visible && reenabled {
                        // EC can ignore colors received while PSEE was disabled; replay once.
                        self.write_keyboard_zones(&mask_payload, &bri_pkt, colors)?;
                        let still_dropped = self.verify_psee_after_wmi_write_locked(&mut st);
                        st.psee_verified_applied && !still_dropped
                    } else {
                        st.psee_verified_applied
                    };
                    st.awaiting_keyboard_write = !verified;
                    // Keep an overdue check due until readback succeeds. Otherwise
                    // an engine retry can cache an unverified frame as applied.
                    if verified || self.physical_memory.is_none() {
                        st.next_psee_check_ms =
                            now_ms.saturating_add(Self::FRAME_PSEE_RETRY_COOLDOWN_MS);
                    }
                    verified
                } else {
                    let verified = !self.requires_psee_enable || st.psee_verified_applied;
                    st.awaiting_keyboard_write = !verified;
                    verified
                };
                if self.requires_psee_enable && !visible {
                    // Typing effects fade to black even at nonzero brightness.
                    // Verify the next burst even inside the periodic check interval.
                    st.awaiting_visible_frame = true;
                } else if should_verify_visible && psee_verified {
                    st.awaiting_visible_frame = false;
                }
                if self.requires_psee_enable
                    && should_verify_visible
                    && !psee_verified
                    && self.physical_memory.is_some()
                {
                    return Err(LightingDeviceError::Io(
                        "Acer EC keyboard enablement could not be verified.".into(),
                    ));
                }
                Ok(psee_verified)
            })();
            if result.is_err() {
                st.awaiting_keyboard_write = was_awaiting_write;
                st.awaiting_visible_frame = was_awaiting_visible;
                st.psee_verified_applied = false;
                if !was_owned {
                    self.restore_psee_locked(&mut st);
                }
            }
            return result;
        }

        if self.is_logo() {
            let (r, g, b) = unpack_bbggrr(colors[0]);
            self.apply_logo_locked(
                &mut st,
                r,
                g,
                b,
                brightness,
                0,
                1,
                commit_multiple_rounds,
            )?;
            return Ok(true);
        }

        let bar_mask = AcerEcLightingProtocol::create_lightbar_led_mask(
            self.capabilities.major,
            self.capabilities.minor,
            self.side_selector,
            colors,
        )
        .map_err(LightingDeviceError::Protocol)?;
        let bar_bri = AcerEcLightingProtocol::create_lightbar_brightness(brightness).to_vec();
        let rounds = if commit_multiple_rounds {
            AcerEcLightingProtocol::LIGHTBAR_COMMIT_ROUNDS
        } else {
            1
        };
        for round in 0..rounds {
            if round > 0 {
                self.cancellation.wait(
                    self.timing.as_ref(),
                    AcerEcLightingProtocol::LIGHTBAR_COMMIT_GAP_MS,
                )?;
            }
            self.invoke_checked("SetGamingLED", EcWmiPayload::Bytes(bar_mask.clone()))?;
            self.invoke_checked("SetGamingKBBacklight", EcWmiPayload::Bytes(bar_bri.clone()))?;
            for (i, &color) in colors.iter().enumerate() {
                let (r, g, b) = unpack_bbggrr(color);
                let payload =
                    AcerEcLightingProtocol::create_lightbar_color(self.side_selector, i, r, g, b)
                        .map_err(LightingDeviceError::Protocol)?;
                self.invoke_checked("SetGamingRgbKb", EcWmiPayload::U64(payload))?;
            }
        }
        Ok(true)
    }

    fn write_keyboard_zones(
        &self,
        mask_payload: &EcWmiPayload,
        bri_pkt: &[u8],
        colors: &[u32],
    ) -> Result<(), LightingDeviceError> {
        self.invoke_checked("SetGamingLED", mask_payload.clone())?;
        self.invoke_checked(
            "SetGamingKBBacklight",
            EcWmiPayload::Bytes(bri_pkt.to_vec()),
        )?;
        for (i, &color) in colors.iter().enumerate() {
            let (r, g, b) = unpack_bbggrr(color);
            let payload = encode_kb_zone_color_payload(i, r, g, b, self.schema.zone_color_as_u32)?;
            self.invoke_checked("SetGamingRgbKb", payload)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_mode(
        &self,
        mode: u8,
        speed: u8,
        brightness: u8,
        direction: u8,
        red: u8,
        green: u8,
        blue: u8,
    ) -> Result<(), LightingDeviceError> {
        let _gate = EcGate::enter()?;
        let mut st = self.acquire_state()?;

        if self.is_keyboard() {
            let was_owned = st.psee_owned_by_us;
            let was_awaiting_write = st.awaiting_keyboard_write;
            let result = (|| -> Result<(), LightingDeviceError> {
                self.ensure_keyboard_ready_locked(&mut st, true);
                if self.schema.led_mask_as_u64 && self.led_count > 0 {
                    let all_enabled = vec![1u32; self.led_count.min(4)];
                    let mask = encode_kb_led_mask_payload(
                        self.capabilities.major,
                        self.capabilities.minor,
                        &all_enabled,
                        true,
                    )?;
                    self.invoke_checked("SetGamingLED", mask)?;
                }
                let pkt = AcerEcLightingProtocol::create_keyboard_mode(
                    mode, speed, brightness, direction, red, green, blue,
                )
                .to_vec();
                self.invoke_checked("SetGamingKBBacklight", EcWmiPayload::Bytes(pkt))?;
                if self.requires_psee_enable {
                    let _ = self.verify_psee_after_wmi_write_locked(&mut st);
                }
                st.awaiting_keyboard_write = false;
                Ok(())
            })();
            if result.is_err() {
                st.awaiting_keyboard_write = was_awaiting_write;
                st.psee_verified_applied = false;
                if !was_owned {
                    self.restore_psee_locked(&mut st);
                }
            }
            return result;
        }

        if self.is_logo() {
            let behavior = match mode {
                1 | 3 | 4 => mode,
                _ => {
                    return Err(LightingDeviceError::InvalidArgument(
                        "Unsupported EC logo effect mode.".into(),
                    ));
                }
            };
            let wire_speed = if behavior == 1 { 0 } else { speed.clamp(1, 9) };
            let (lr, lg, lb) = if behavior == 4 {
                (0, 0, 0)
            } else {
                (red, green, blue)
            };
            return self
                .apply_logo_locked(&mut st, lr, lg, lb, brightness, wire_speed, behavior, true);
        }

        let all_enabled = vec![1u32; self.led_count];
        let bar_mask = AcerEcLightingProtocol::create_lightbar_led_mask(
            self.capabilities.major,
            self.capabilities.minor,
            self.side_selector,
            &all_enabled,
        )
        .map_err(LightingDeviceError::Protocol)?;
        let bar_mode = AcerEcLightingProtocol::create_lightbar_mode(
            mode, speed, brightness, direction, red, green, blue,
        )
        .to_vec();
        for round in 0..AcerEcLightingProtocol::LIGHTBAR_COMMIT_ROUNDS {
            if round > 0 {
                self.cancellation.wait(
                    self.timing.as_ref(),
                    AcerEcLightingProtocol::LIGHTBAR_COMMIT_GAP_MS,
                )?;
            }
            self.invoke_checked("SetGamingLED", EcWmiPayload::Bytes(bar_mask.clone()))?;
            self.invoke_checked(
                "SetGamingKBBacklight",
                EcWmiPayload::Bytes(bar_mode.clone()),
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_logo_locked(
        &self,
        st: &mut AcerEcState,
        red: u8,
        green: u8,
        blue: u8,
        brightness: u8,
        speed: u8,
        behavior: u8,
        explicit_apply: bool,
    ) -> Result<(), LightingDeviceError> {
        let was_owned = st.psee_owned_by_us;
        let result = (|| -> Result<(), LightingDeviceError> {
            let verify = self.requires_psee_enable
                && brightness > 0
                && (explicit_apply || !st.psee_verified_applied);
            if verify {
                if explicit_apply || self.timing.now_ms() >= st.next_psee_retry_ms {
                    st.psee_verified_applied = false;
                    self.ensure_psee_enabled_locked(st);
                }
                if !st.psee_verified_applied {
                    return Err(LightingDeviceError::Io(
                        "Acer EC logo enablement could not be verified.".into(),
                    ));
                }
            }
            let color = AcerEcLightingProtocol::create_logo_led_color_payload(
                red, green, blue, brightness, speed, 1,
            );
            for _attempt in 0..2 {
                self.invoke_checked("SetGamingLEDColor", EcWmiPayload::U64(color))?;
                if verify || explicit_apply || st.last_logo_behavior != Some(behavior) {
                    let beh_payload =
                        AcerEcLightingProtocol::create_logo_led_behavior_payload(behavior, 1);
                    self.invoke_checked("SetGamingLEDBehavior", EcWmiPayload::U64(beh_payload))?;
                    st.last_logo_behavior = Some(behavior);
                }
                if !verify {
                    return Ok(());
                }
                if self.verify_psee_after_wmi_write_locked(st) {
                    continue;
                }
                if !st.psee_verified_applied {
                    return Err(LightingDeviceError::Io(
                        "Acer EC logo enablement could not be verified after the lighting update."
                            .into(),
                    ));
                }
                if !explicit_apply || !self.can_read_logo {
                    return Ok(());
                }
                let actual_behavior = self
                    .transport
                    .read_logo("GetGamingLEDBehavior")?
                    .ok_or_else(|| {
                        LightingDeviceError::Io("Acer EC logo behavior readback failed.".into())
                    })?;
                let actual_color =
                    self.transport
                        .read_logo("GetGamingLEDColor")?
                        .ok_or_else(|| {
                            LightingDeviceError::Io("Acer EC logo color readback failed.".into())
                        })?;
                if actual_behavior == behavior as u64 && actual_color == (color >> 8) {
                    return Ok(());
                }
            }
            Err(LightingDeviceError::Io(
                "Acer EC logo enablement or settings did not match after retry.".into(),
            ))
        })();

        if result.is_err() {
            st.last_logo_behavior = None;
            st.psee_verified_applied = false;
            if !was_owned {
                self.restore_psee_locked(st);
            }
        }
        result
    }

    pub fn try_read_brightness(&self) -> Option<u8> {
        let _gate = EcGate::enter().ok()?;
        let _st = self.acquire_state().ok()?;
        let slots: &[Option<u32>] = if !self.schema.get_backlight_takes_input {
            &[None]
        } else if self.is_keyboard() {
            &[Some(1)]
        } else {
            &[Some(1), Some(2), Some(3)]
        };
        for &slot in slots {
            if let Ok(Some(bytes)) = self.transport.get_backlight(slot)
                && bytes.len() >= 3
            {
                return Some(bytes[2].min(100));
            }
        }
        None
    }

    /// Clears sleep-volatile state so the next write re-verifies initialization and PSEE.
    pub fn reset_platform_enablement_verification(&self) {
        self.reset_pending.store(true, Ordering::Release);
    }

    fn acquire_state(&self) -> Result<MutexGuard<'_, AcerEcState>, LightingDeviceError> {
        let mut st = try_state(&self.state)?;
        self.cancellation.check()?;
        if !self.reset_pending.swap(false, Ordering::AcqRel) {
            return Ok(st);
        }
        st.keyboard_initialized = false;
        let awaiting = self.is_keyboard() && self.requires_psee_enable;
        st.awaiting_keyboard_write = awaiting;
        st.awaiting_visible_frame = awaiting;
        st.psee_verified_applied = false;
        st.next_psee_retry_ms = 0;
        st.next_psee_check_ms = 0;
        st.last_logo_behavior = None;
        Ok(st)
    }

    pub fn verify_psee_readback(&self) -> PseeVerificationResult {
        let inaccessible = || PseeVerificationResult {
            supported: self.is_keyboard() && self.requires_psee_enable,
            verified: false,
            register_value: None,
            summary: "EC transport inaccessible".into(),
        };
        let Ok(_gate) = EcGate::enter() else {
            return inaccessible();
        };
        let Ok(mut st) = self.acquire_state() else {
            return inaccessible();
        };
        if !self.is_keyboard() || !self.requires_psee_enable {
            return PseeVerificationResult {
                supported: false,
                verified: false,
                register_value: None,
                summary: "not applicable".into(),
            };
        }
        if st.awaiting_keyboard_write {
            return PseeVerificationResult {
                supported: true,
                verified: false,
                register_value: None,
                summary: "waiting for keyboard lighting write".into(),
            };
        }
        let Some(mem) = &self.physical_memory else {
            st.psee_verified_applied = false;
            return PseeVerificationResult {
                supported: true,
                verified: false,
                register_value: None,
                summary: "physical memory access unavailable".into(),
            };
        };
        let Some(current) =
            mem.read_physical_byte(AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS)
        else {
            st.psee_verified_applied = false;
            return PseeVerificationResult {
                supported: true,
                verified: false,
                register_value: None,
                summary: "register read failed".into(),
            };
        };
        let bit_set = (current & AcerEcLightingProtocol::CLUBMAN_PSEE_BIT_MASK) != 0;
        st.initial_psee_was_set.get_or_insert(bit_set);
        st.psee_verified_applied = bit_set;
        PseeVerificationResult {
            supported: true,
            verified: bit_set,
            register_value: Some(current),
            summary: if bit_set {
                format!("verified (0x{current:02X})")
            } else {
                format!("bit 4 clear (0x{current:02X})")
            },
        }
    }

    pub fn dispose(&self) {
        if !self.cancellation.cancel() || !self.requires_psee_enable {
            return;
        }
        let Some(memory) = &self.physical_memory else {
            return;
        };
        if self.state.try_lock().is_ok_and(|st| !st.psee_owned_by_us) {
            return;
        }
        PENDING_RESTORES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(PendingRestore {
                state: Arc::clone(&self.state),
                memory: Arc::clone(memory),
            });
        // An existing transaction drains the request on exit. Otherwise
        // acquire now to finish normal disposal synchronously.
        drop(EcGate::enter());
    }

    fn ensure_keyboard_ready_locked(&self, st: &mut AcerEcState, allow_immediate_retry: bool) {
        if !self.is_keyboard() {
            return;
        }
        if self.schema.led_mask_as_u64 && !st.keyboard_initialized {
            st.keyboard_initialized = true;
            if self.schema.supports_get_gaming_sys_info {
                let _ = self.transport.invoke_sys_info(0);
            }
        }
        if self.requires_psee_enable
            && !st.psee_verified_applied
            && (allow_immediate_retry || self.timing.now_ms() >= st.next_psee_retry_ms)
        {
            self.ensure_psee_enabled_locked(st);
        }
    }

    fn ensure_psee_enabled_locked(&self, st: &mut AcerEcState) {
        let Some(mem) = &self.physical_memory else {
            st.next_psee_retry_ms = self
                .timing
                .now_ms()
                .saturating_add(Self::FRAME_PSEE_RETRY_COOLDOWN_MS);
            return;
        };
        let addr = AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS;
        let mask = AcerEcLightingProtocol::CLUBMAN_PSEE_BIT_MASK;
        let Some(current) = mem.read_physical_byte(addr) else {
            st.next_psee_retry_ms = self
                .timing
                .now_ms()
                .saturating_add(Self::FRAME_PSEE_RETRY_COOLDOWN_MS);
            return;
        };
        let is_set = (current & mask) != 0;
        st.initial_psee_was_set.get_or_insert(is_set);
        if is_set {
            st.psee_verified_applied = true;
            st.next_psee_retry_ms = 0;
            return;
        }
        let target = current | mask;
        let written = mem.write_physical_byte(addr, target);
        // Retain rollback ownership even if the immediate readback fails after a successful write.
        if written && st.initial_psee_was_set == Some(false) {
            st.psee_owned_by_us = true;
        }
        let verified = written
            && mem
                .read_physical_byte(addr)
                .is_some_and(|v| (v & mask) != 0);
        if verified {
            st.psee_verified_applied = true;
            st.next_psee_retry_ms = 0;
        } else {
            st.next_psee_retry_ms = self
                .timing
                .now_ms()
                .saturating_add(Self::FRAME_PSEE_RETRY_COOLDOWN_MS);
        }
    }

    fn verify_psee_after_wmi_write_locked(&self, st: &mut AcerEcState) -> bool {
        let Some(mem) = &self.physical_memory else {
            st.psee_verified_applied = false;
            return false;
        };
        let addr = AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS;
        let mask = AcerEcLightingProtocol::CLUBMAN_PSEE_BIT_MASK;
        let Some(current) = mem.read_physical_byte(addr) else {
            st.psee_verified_applied = false;
            return false;
        };
        if (current & mask) != 0 {
            st.initial_psee_was_set.get_or_insert(true);
            st.psee_verified_applied = true;
            return false;
        }
        st.psee_verified_applied = false;
        st.initial_psee_was_set.get_or_insert(false);
        self.ensure_psee_enabled_locked(st);
        st.psee_verified_applied
    }

    fn restore_psee_locked(&self, st: &mut AcerEcState) {
        if let Some(mem) = &self.physical_memory {
            Self::restore_owned_psee(st, mem.as_ref());
        }
    }

    fn restore_owned_psee(st: &mut AcerEcState, mem: &dyn PhysicalMemoryByteAccess) {
        if !st.psee_owned_by_us || st.initial_psee_was_set != Some(false) {
            return;
        }
        let addr = AcerEcLightingProtocol::CLUBMAN_PSEE_PHYSICAL_ADDRESS;
        let mask = AcerEcLightingProtocol::CLUBMAN_PSEE_BIT_MASK;
        let Some(current) = mem.read_physical_byte(addr) else {
            return;
        };
        if (current & mask) != 0 {
            let restored = current & !mask;
            if !mem.write_physical_byte(addr, restored)
                || !mem
                    .read_physical_byte(addr)
                    .is_some_and(|v| (v & mask) == 0)
            {
                return;
            }
        }
        st.psee_owned_by_us = false;
    }

    fn invoke_checked(&self, method: &str, input: EcWmiPayload) -> Result<(), LightingDeviceError> {
        self.cancellation.check()?;
        let fmt_in = input.format_for_error();
        let result = self.transport.invoke(method, input)?;
        if (result & 0xFF) != 0 {
            return Err(LightingDeviceError::Rejected(format!(
                "Acer EC {method} rejected the lighting update (gmOutput=0x{result:08X}, gmInput={fmt_in})."
            )));
        }
        // Matches published PreySense v3.4.8.5 (`AcerEcLightingDevice.cs`): no unconditional
        // 30 ms per-write sleep holding the EC transport gate. Continuous EC streaming is
        // capped at 10 FPS by `UnifiedLightingEngine`, and PH16-71 static lightbar commits
        // retain their verified 3x65 ms workaround.
        Ok(())
    }
}

impl Drop for AcerEcLightingDevice {
    fn drop(&mut self) {
        self.dispose();
    }
}

fn encode_kb_led_mask_payload(
    major: i32,
    minor: i32,
    colors: &[u32],
    as_u64: bool,
) -> Result<EcWmiPayload, LightingDeviceError> {
    let packet = AcerEcLightingProtocol::create_keyboard_led_mask(major, minor, colors)
        .map_err(LightingDeviceError::Protocol)?;
    if as_u64 {
        let mut buf = [0u8; 8];
        buf.copy_from_slice(&packet[..8]);
        Ok(EcWmiPayload::U64(u64::from_le_bytes(buf)))
    } else {
        Ok(EcWmiPayload::Bytes(packet))
    }
}

fn encode_kb_zone_color_payload(
    zone: usize,
    red: u8,
    green: u8,
    blue: u8,
    as_u32: bool,
) -> Result<EcWmiPayload, LightingDeviceError> {
    let packed = AcerEcLightingProtocol::create_keyboard_zone_color(zone, red, green, blue)
        .map_err(LightingDeviceError::Protocol)?;
    if as_u32 {
        let v = u32::try_from(packed).map_err(|_| {
            LightingDeviceError::Protocol("zone color payload overflowed u32".into())
        })?;
        Ok(EcWmiPayload::U32(v))
    } else {
        Ok(EcWmiPayload::U64(packed))
    }
}

/// [`LightingTransportSink`] adapter over [`AcerEcLightingDevice`] (10 FPS cap).
pub struct AcerEcTransportSink {
    device: Arc<AcerEcLightingDevice>,
    on_hardware_applied: Option<Arc<dyn Fn(u8) + Send + Sync>>,
    kind: LightingSinkKind,
    led_count: usize,
    leds_scratch: Vec<LightingRgb>,
    packed_scratch: Vec<u32>,
    verify_next_visible_frame: bool,
}

impl fmt::Debug for AcerEcTransportSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcerEcTransportSink")
            .field("device_id", &self.device.id)
            .field("kind", &self.kind)
            .field("led_count", &self.led_count)
            .finish()
    }
}

impl AcerEcTransportSink {
    pub fn new(
        device: Arc<AcerEcLightingDevice>,
        on_hardware_applied: Option<Arc<dyn Fn(u8) + Send + Sync>>,
    ) -> Self {
        let led_count = device.led_count.max(1);
        let kind = if device.is_keyboard() {
            LightingSinkKind::ZoneKeyboard
        } else if device.is_logo() {
            LightingSinkKind::CoverLogo
        } else {
            LightingSinkKind::LightBar
        };
        let verify_next_visible_frame = device.is_keyboard() && device.requires_psee_enable;
        Self {
            device,
            on_hardware_applied,
            kind,
            led_count,
            leds_scratch: vec![LightingRgb::BLACK; led_count],
            packed_scratch: vec![0u32; led_count],
            verify_next_visible_frame,
        }
    }

    pub fn apply_built_in_hardware_effect(
        &mut self,
        effect: BuiltInEffect,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
    ) -> bool {
        let bri = brightness_percent.min(100);
        if self.device.is_logo() {
            if effect == BuiltInEffect::Static {
                self.packed_scratch[0] = LightingSinkHelpers::pack_bbggrr(color);
                return self
                    .device
                    .apply_colors(&self.packed_scratch[..1], bri)
                    .is_ok();
            }
            let logo_mode = if effect == BuiltInEffect::Breathing {
                3
            } else {
                4
            };
            let speed = ((speed_percent.max(1) as f64) / 10.0)
                .round()
                .clamp(1.0, 9.0) as u8;
            return self
                .device
                .apply_mode(logo_mode, speed, bri, 0, color.r, color.g, color.b)
                .is_ok();
        }
        let ec_mode = LightingSinkHelpers::map_built_in_to_legacy_keyboard_mode(effect);
        let ok = if ec_mode == 0 {
            self.packed_scratch
                .fill(LightingSinkHelpers::pack_bbggrr(color));
            self.device.apply_colors(&self.packed_scratch, bri).is_ok()
        } else {
            let speed = ((speed_percent.max(1) as f64) / 10.0)
                .round()
                .clamp(1.0, 9.0) as u8;
            let dir = AcerHidLightingProtocol::native_direction(direction.clamp(0, 5)).unwrap_or(1);
            self.device
                .apply_mode(ec_mode, speed, bri, dir, color.r, color.g, color.b)
                .is_ok()
        };
        if ok
            && self.kind == LightingSinkKind::ZoneKeyboard
            && let Some(cb) = &self.on_hardware_applied
        {
            cb(bri);
        }
        ok
    }
}

impl LightingTransportSink for AcerEcTransportSink {
    fn device_id(&self) -> &str {
        &self.device.id
    }

    fn kind(&self) -> LightingSinkKind {
        self.kind
    }

    fn led_count(&self) -> usize {
        self.led_count
    }

    fn max_target_fps(&self) -> u32 {
        EC_WMI_MAX_FPS
    }

    fn supports_hardware_effects(&self) -> bool {
        true
    }

    fn apply_frame(&mut self, frame_cells: &[LightingRgb], brightness_percent: u8) -> bool {
        FrameProjection::project_to_leds(frame_cells, self.kind, &mut self.leds_scratch);
        for (dst, &c) in self.packed_scratch.iter_mut().zip(&self.leds_scratch) {
            *dst = LightingSinkHelpers::pack_bbggrr(c);
        }
        let bri = brightness_percent.min(100);
        let visible = bri > 0 && self.packed_scratch.iter().any(|&c| c != 0);
        let verify = self.verify_next_visible_frame && visible;
        match self
            .device
            .apply_colors_core(&self.packed_scratch, bri, false, verify)
        {
            Ok(verified) => {
                if verify && verified {
                    self.verify_next_visible_frame = false;
                }
                true
            }
            Err(_) => false,
        }
    }

    fn apply_static(&mut self, led_colors: &[LightingRgb], brightness_percent: u8) -> bool {
        if led_colors.is_empty() {
            return false;
        }
        for i in 0..self.led_count {
            let c = led_colors.get(i).copied().unwrap_or(led_colors[0]);
            self.packed_scratch[i] = LightingSinkHelpers::pack_bbggrr(c);
        }
        let bri = brightness_percent.min(100);
        let ok = self.device.apply_colors(&self.packed_scratch, bri).is_ok();
        if ok
            && self.kind == LightingSinkKind::ZoneKeyboard
            && let Some(cb) = &self.on_hardware_applied
        {
            cb(bri);
        }
        ok
    }

    fn apply_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        _random_colors: bool,
    ) -> bool {
        let Some(bi) = built_in_from_i32(mode_id) else {
            return false;
        };
        self.apply_built_in_hardware_effect(bi, color, speed_percent, brightness_percent, direction)
    }
}

fn built_in_from_i32(value: i32) -> Option<BuiltInEffect> {
    BuiltInEffect::ALL
        .iter()
        .copied()
        .find(|&b| b as i32 == value)
}

// ── 3. AcerHidLightingDevice ──────────────────────────────────────────────────

struct AcerHidInner {
    transport: Box<dyn HidReportTransport>,
    report_buffer: Vec<u8>,
}

/// Descriptor-validated Acer KYD100 HID target advertised by `0xA1` and confirmed by `0xA3`.
/// All `A1`, `A2 -> 20 ms -> A3`, `A4`, and close operations are serialized by [`transport_gate`].
pub struct AcerHidLightingDevice {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub target: u8,
    pub led_count: usize,
    pub maximum_speed: u8,
    pub modes: Vec<AcerHidLightingMode>,
    path: String,
    update_widths: HashMap<u16, usize>,
    opener: Option<Arc<dyn HidTransportOpener>>,
    timing: Arc<dyn DeviceTiming>,
    inner: DeviceState<AcerHidInner>,
}

impl fmt::Debug for AcerHidLightingDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcerHidLightingDevice")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("target", &format_args!("0x{:02X}", self.target))
            .field("led_count", &self.led_count)
            .field("maximum_speed", &self.maximum_speed)
            .finish_non_exhaustive()
    }
}

impl AcerHidLightingDevice {
    pub const KYD100_MAX_RETRY_ATTEMPTS: usize = 5;
    pub const KYD100_RETRY_BACKOFF_MS: u64 = 20;

    pub fn new(
        path: &str,
        transport: Box<dyn HidReportTransport>,
        report_length: usize,
        update_widths: HashMap<u16, usize>,
        info: AcerHidLightingBaseInfo,
    ) -> Result<Self, LightingDeviceError> {
        Self::with_recovery(
            path,
            transport,
            report_length,
            update_widths,
            info,
            None,
            None,
        )
    }

    pub fn with_recovery(
        path: &str,
        transport: Box<dyn HidReportTransport>,
        report_length: usize,
        update_widths: HashMap<u16, usize>,
        info: AcerHidLightingBaseInfo,
        opener: Option<Arc<dyn HidTransportOpener>>,
        timing: Option<Arc<dyn DeviceTiming>>,
    ) -> Result<Self, LightingDeviceError> {
        let led_count = if AcerHidLightingProtocol::is_logo_or_hotkey_target(info.target) {
            info.led_count.max(1)
        } else {
            info.led_count
        };
        if led_count == 0 || led_count > 16 {
            return Err(LightingDeviceError::InvalidArgument(format!(
                "Acer HID led_count {} out of range 1..=16",
                info.led_count
            )));
        }
        // Validate descriptor widths before exposing a writable target.
        let _ = AcerHidLightingProtocol::create_update_report(
            report_length,
            info.target,
            2,
            0,
            0,
            0,
            0,
            0,
            0,
            1,
            &update_widths,
        )
        .map_err(LightingDeviceError::Protocol)?;
        let kind = match info.target {
            0x21 => "Keyboard",
            0x20..=0x25 => "Lightbar",
            0x64 | 0x65 => "Hotkey",
            _ => "Logo",
        }
        .to_string();
        let name = match info.target {
            0x20 => "Lightbar",
            0x21 => "Keyboard",
            0x22 => "Front Lightbar",
            0x23 => "Left Lightbar",
            0x24 => "Right Lightbar",
            0x25 => "Rear Lightbar",
            0x64 => "Turbo Key",
            0x65 => "Mode Key",
            0x80 => "Logo",
            0x83 => "Cover Logo",
            0x84 => "Base Logo",
            _ => "Acer lighting",
        }
        .to_string();
        let id = format!("acer-hid-{}-{:02X}", hid_path_hash12(path), info.target);
        Ok(Self {
            id,
            name,
            kind,
            target: info.target,
            led_count,
            maximum_speed: info.maximum_speed,
            modes: AcerHidLightingProtocol::get_modes(info.effect_mask),
            path: path.to_string(),
            update_widths,
            opener,
            timing: timing.unwrap_or_else(default_timing),
            inner: DeviceState::new(AcerHidInner {
                transport,
                report_buffer: vec![0u8; report_length],
            }),
        })
    }

    pub fn has_direction_field(&self) -> bool {
        self.update_widths.contains_key(&0x44)
    }

    pub const fn is_hotkey_target(&self) -> bool {
        matches!(self.target, 0x64 | 0x65)
    }

    /// Reads descriptors and `A1`/`A3` (using `A2` only to select the target for `A3`; never sends `A4`).
    pub fn discover_with_opener(
        opener: &dyn HidTransportOpener,
        hid_paths: &[String],
        timing: Option<Arc<dyn DeviceTiming>>,
    ) -> (Vec<Self>, String) {
        Self::discover_core(opener, None, hid_paths, timing)
    }

    /// Like [`Self::discover_with_opener`], retaining `Arc<dyn HidTransportOpener>` on each
    /// discovered target so `0xFF5A` update writes can close/reopen handles up to 5 times.
    pub fn discover_with_shared_opener(
        opener: Arc<dyn HidTransportOpener>,
        hid_paths: &[String],
        timing: Option<Arc<dyn DeviceTiming>>,
    ) -> (Vec<Self>, String) {
        let opener_ref: &dyn HidTransportOpener = opener.as_ref();
        Self::discover_core(opener_ref, Some(Arc::clone(&opener)), hid_paths, timing)
    }

    fn discover_core(
        opener: &dyn HidTransportOpener,
        shared_opener: Option<Arc<dyn HidTransportOpener>>,
        hid_paths: &[String],
        timing: Option<Arc<dyn DeviceTiming>>,
    ) -> (Vec<Self>, String) {
        let timing = timing.unwrap_or_else(default_timing);
        let mut devices = Vec::new();
        let mut errors = Vec::new();

        for path in hid_paths {
            let meta = match opener.inspect_collection(path) {
                Ok(Some(m)) => m,
                Ok(None) => continue,
                Err(e) => {
                    errors.push(e.to_string());
                    continue;
                }
            };
            if meta.usage_page != EnekRgbProtocol::EXPECTED_USAGE_PAGE
                || !(2..=4096).contains(&meta.feature_report_len)
            {
                continue;
            }
            let Some(update) = meta.feature_value_widths.get(&0xA4) else {
                continue;
            };
            let Some(info_widths) = meta.feature_value_widths.get(&0xA3) else {
                continue;
            };
            let Some(query_widths) = meta.feature_value_widths.get(&0xA2) else {
                continue;
            };
            if query_widths.get(&0x21).copied() != Some(1) || update.get(&0x21).copied() != Some(1)
            {
                continue;
            }
            if [0x41u16, 0x43, 0x45, 0x46, 0x47, 0x48]
                .iter()
                .any(|u| !update.contains_key(u))
            {
                continue;
            }
            let mut probe = match opener.open_collection(path, false) {
                Ok(t) => t,
                Err(e) => {
                    errors.push(e.to_string());
                    continue;
                }
            };
            let len = meta.feature_report_len;
            let mut attr = vec![0u8; len];
            attr[0] = 0xA1;
            let attr_ok = {
                let Ok(_gate) = enter_gate(transport_gate()) else {
                    errors.push("HID lighting transport busy.".into());
                    break;
                };
                probe.get_feature(&mut attr).is_ok()
            };
            if !attr_ok {
                continue;
            }
            for target in AcerHidLightingCapabilities::parse_attribute_report(&attr) {
                let info = Self::query_base_info_with_retry(
                    opener,
                    path,
                    &mut probe,
                    len,
                    target,
                    info_widths,
                    timing.as_ref(),
                );
                let info = match info {
                    Ok(Some(i)) => i,
                    Ok(None) => continue,
                    Err(e) => {
                        errors.push(e.to_string());
                        break;
                    }
                };
                if (info.effect_mask & 2) == 0 {
                    continue;
                }
                let mask_width = update[&0x48];
                if info.led_count > mask_width * 8 {
                    continue;
                }
                let Ok(handle) = opener.open_collection(path, false) else {
                    continue;
                };
                if let Ok(dev) = Self::with_recovery(
                    path,
                    handle,
                    len,
                    update.clone(),
                    info,
                    shared_opener.clone(),
                    Some(Arc::clone(&timing)),
                ) {
                    devices.push(dev);
                }
            }
        }

        let diagnostic = if !devices.is_empty() {
            format!(
                "Confirmed {} advertised Acer HID lighting target(s).",
                devices.len()
            )
        } else if let Some(first_err) = errors.first() {
            format!("Acer HID lighting discovery: {first_err}")
        } else {
            "No supported Acer HID lighting targets advertised.".into()
        };
        (devices, diagnostic)
    }

    /// Queries KYD100 `0xA2 -> 20 ms -> 0xA3` base info up to 5 times, closing and reopening
    /// the HID handle with a 20 ms backoff on transient I/O or malformed reply failures
    /// (matching `AcerECKeyboardController.dll:0x180012250`).
    fn query_base_info_with_retry(
        opener: &dyn HidTransportOpener,
        path: &str,
        probe: &mut Box<dyn HidReportTransport>,
        report_len: usize,
        target: u8,
        info_widths: &HashMap<u16, usize>,
        timing: &dyn DeviceTiming,
    ) -> Result<Option<AcerHidLightingBaseInfo>, LightingDeviceError> {
        for attempt in 0..Self::KYD100_MAX_RETRY_ATTEMPTS {
            if probe.is_closed() {
                match opener.open_collection(path, false) {
                    Ok(reopened) => *probe = reopened,
                    Err(_) => {
                        if attempt + 1 < Self::KYD100_MAX_RETRY_ATTEMPTS {
                            timing.sleep(Duration::from_millis(Self::KYD100_RETRY_BACKOFF_MS));
                        }
                        continue;
                    }
                }
            }
            let attempt_result = {
                let _gate = enter_gate(transport_gate())?;
                let mut req = vec![0u8; report_len];
                req[0] = 0xA2;
                req[1] = target;
                if probe.set_feature(&req).is_err() {
                    None
                } else {
                    timing.sleep(Duration::from_millis(Self::KYD100_RETRY_BACKOFF_MS));
                    let mut resp = vec![0u8; report_len];
                    resp[0] = 0xA3;
                    if probe.get_feature(&mut resp).is_err() {
                        None
                    } else {
                        AcerHidLightingProtocol::parse_base_info(&resp, target, info_widths)
                    }
                }
            };
            if let Some(info) = attempt_result {
                return Ok(Some(info));
            }
            probe.close();
            if attempt + 1 < Self::KYD100_MAX_RETRY_ATTEMPTS {
                timing.sleep(Duration::from_millis(Self::KYD100_RETRY_BACKOFF_MS));
            }
        }
        Ok(None)
    }

    /// Groups identical packed `0x00BBGGRR` colors into combined zone-mask reports (zero inter-zone sleep).
    pub fn apply_colors(&self, colors: &[u32], brightness: u8) -> Result<(), LightingDeviceError> {
        if colors.len() != self.led_count {
            return Err(LightingDeviceError::InvalidArgument(
                "Supply one packed 0x00BBGGRR color per confirmed zone or LED.".into(),
            ));
        }
        let mut groups: [(u32, u16); 16] = [(0, 0); 16];
        let mut group_count = 0usize;
        for (i, &color) in colors.iter().enumerate() {
            let bit = 1u16.checked_shl(i as u32).unwrap_or(0);
            if let Some(existing) = groups[..group_count].iter_mut().find(|g| g.0 == color) {
                existing.1 |= bit;
            } else if group_count < groups.len() {
                groups[group_count] = (color, bit);
                group_count += 1;
            }
        }
        let mut inner = self.inner.acquire()?;
        for &(color, mask) in &groups[..group_count] {
            let (mut r, mut g, mut b) = unpack_bbggrr(color);
            let mut bri = brightness;
            if self.is_hotkey_target() {
                (r, g, b, bri) = AcerHidLightingProtocol::bake_static_brightness(bri, r, g, b);
            }
            self.send_with_retry(&mut inner, 2, 0, 0, bri, r, g, b, mask)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_mode(
        &self,
        mode: u8,
        speed: u8,
        brightness: u8,
        direction: u8,
        mut red: u8,
        mut green: u8,
        mut blue: u8,
    ) -> Result<(), LightingDeviceError> {
        if !self.modes.iter().any(|m| m.value == mode) {
            return Err(LightingDeviceError::Unsupported(
                "The target does not advertise this verified effect.".into(),
            ));
        }
        if speed > self.maximum_speed {
            return Err(LightingDeviceError::InvalidArgument(format!(
                "speed {speed} exceeds target maximum {}",
                self.maximum_speed
            )));
        }
        let zone_mask = if self.led_count >= 16 {
            0xFFFF
        } else {
            (1u16 << self.led_count) - 1
        };
        let mut bri = brightness;
        if mode == 2 && self.is_hotkey_target() {
            (red, green, blue, bri) =
                AcerHidLightingProtocol::bake_static_brightness(bri, red, green, blue);
        }
        let mut inner = self.inner.acquire()?;
        self.send_with_retry(
            &mut inner, mode, speed, direction, bri, red, green, blue, zone_mask,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn send_with_retry(
        &self,
        inner: &mut AcerHidInner,
        mode: u8,
        speed: u8,
        direction: u8,
        brightness: u8,
        red: u8,
        green: u8,
        blue: u8,
        zone: u16,
    ) -> Result<(), LightingDeviceError> {
        self.inner.cancellation.check()?;
        if inner.transport.is_closed() && self.opener.is_none() {
            return Err(LightingDeviceError::Closed("AcerHidLightingDevice"));
        }
        AcerHidLightingProtocol::write_update_report(
            &mut inner.report_buffer,
            self.target,
            mode,
            speed,
            direction,
            brightness,
            red,
            green,
            blue,
            zone,
            &self.update_widths,
        )
        .map_err(LightingDeviceError::Protocol)?;

        let mut last_err = None;
        for attempt in 0..Self::KYD100_MAX_RETRY_ATTEMPTS {
            self.inner.cancellation.check()?;
            let attempt_res = {
                // Acquire the shared HID gate per attempt so 20 ms retry backoffs
                // never starve concurrent ENEK5130 keyboard streaming.
                let _gate = enter_gate(transport_gate())?;
                if inner.transport.is_closed() {
                    let Some(opener) = &self.opener else {
                        return Err(LightingDeviceError::Closed("AcerHidLightingDevice"));
                    };
                    match opener.open_collection(&self.path, false) {
                        Ok(reopened) => inner.transport = reopened,
                        Err(e) => Err(e)?,
                    }
                }
                match inner.transport.set_feature(&inner.report_buffer) {
                    Ok(()) => Ok(()),
                    Err(e) => {
                        if self.opener.is_some() {
                            inner.transport.close();
                        }
                        Err(e)
                    }
                }
            };
            match attempt_res {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last_err = Some(e);
                    if attempt + 1 < Self::KYD100_MAX_RETRY_ATTEMPTS {
                        self.inner
                            .cancellation
                            .wait(self.timing.as_ref(), Self::KYD100_RETRY_BACKOFF_MS)?;
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| {
            LightingDeviceError::Io("Acer HID lighting update failed after retries.".into())
        }))
    }

    pub fn dispose(&self) {
        if let Some(mut inner) = self.inner.close() {
            inner.transport.close();
        }
    }
}

/// [`LightingTransportSink`] adapter over [`AcerHidLightingDevice`] (60 FPS cap).
pub struct AcerHidTransportSink {
    device: Arc<AcerHidLightingDevice>,
    on_hardware_applied: Option<Arc<dyn Fn(u8) + Send + Sync>>,
    kind: LightingSinkKind,
    led_count: usize,
    leds_scratch: Vec<LightingRgb>,
    packed_scratch: Vec<u32>,
}

impl fmt::Debug for AcerHidTransportSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcerHidTransportSink")
            .field("device_id", &self.device.id)
            .field("kind", &self.kind)
            .field("led_count", &self.led_count)
            .finish()
    }
}

impl AcerHidTransportSink {
    pub fn new(
        device: Arc<AcerHidLightingDevice>,
        on_hardware_applied: Option<Arc<dyn Fn(u8) + Send + Sync>>,
    ) -> Self {
        let led_count = device.led_count.max(1);
        let kind = match device.target {
            0x21 => LightingSinkKind::ZoneKeyboard,
            0x20..=0x25 => LightingSinkKind::LightBar,
            0x64 | 0x65 => LightingSinkKind::ModeKey,
            _ => LightingSinkKind::CoverLogo,
        };
        Self {
            device,
            on_hardware_applied,
            kind,
            led_count,
            leds_scratch: vec![LightingRgb::BLACK; led_count],
            packed_scratch: vec![0u32; led_count],
        }
    }

    pub fn apply_built_in_hardware_effect(
        &mut self,
        effect: BuiltInEffect,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
    ) -> bool {
        let hid_mode = LightingSinkHelpers::map_built_in_to_acer_hid_mode(effect);
        self.apply_resolved(
            hid_mode,
            color,
            speed_percent,
            brightness_percent,
            direction,
        )
    }

    fn apply_resolved(
        &mut self,
        mut hid_mode: u8,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
    ) -> bool {
        if !self.device.modes.iter().any(|m| m.value == hid_mode) {
            hid_mode = self.device.modes.first().map_or(2, |m| m.value);
        }
        let bri = brightness_percent.min(100);
        let ok = if hid_mode == 2 {
            self.packed_scratch
                .fill(LightingSinkHelpers::pack_bbggrr(color));
            self.device.apply_colors(&self.packed_scratch, bri).is_ok()
        } else {
            let speed = if self.device.maximum_speed == 0 {
                0
            } else {
                LightingModeInfo::native_speed(
                    speed_percent as i32,
                    1,
                    self.device.maximum_speed as i32,
                ) as u8
            };
            let dir = if self.device.has_direction_field() {
                AcerHidLightingProtocol::native_direction(direction.clamp(0, 5)).unwrap_or(0)
            } else {
                0
            };
            self.device
                .apply_mode(hid_mode, speed, bri, dir, color.r, color.g, color.b)
                .is_ok()
        };
        if ok
            && self.kind == LightingSinkKind::ZoneKeyboard
            && let Some(cb) = &self.on_hardware_applied
        {
            cb(bri);
        }
        ok
    }
}

impl LightingTransportSink for AcerHidTransportSink {
    fn device_id(&self) -> &str {
        &self.device.id
    }

    fn kind(&self) -> LightingSinkKind {
        self.kind
    }

    fn led_count(&self) -> usize {
        self.led_count
    }

    fn max_target_fps(&self) -> u32 {
        HID_BAR_LOGO_MAX_FPS
    }

    fn supports_hardware_effects(&self) -> bool {
        true
    }

    fn apply_frame(&mut self, frame_cells: &[LightingRgb], brightness_percent: u8) -> bool {
        FrameProjection::project_to_leds(frame_cells, self.kind, &mut self.leds_scratch);
        for (dst, &c) in self.packed_scratch.iter_mut().zip(&self.leds_scratch) {
            *dst = LightingSinkHelpers::pack_bbggrr(c);
        }
        self.device
            .apply_colors(&self.packed_scratch, brightness_percent.min(100))
            .is_ok()
    }

    fn apply_static(&mut self, led_colors: &[LightingRgb], brightness_percent: u8) -> bool {
        if led_colors.is_empty() {
            return false;
        }
        for i in 0..self.led_count {
            let c = led_colors.get(i).copied().unwrap_or(led_colors[0]);
            self.packed_scratch[i] = LightingSinkHelpers::pack_bbggrr(c);
        }
        let bri = brightness_percent.min(100);
        let ok = self.device.apply_colors(&self.packed_scratch, bri).is_ok();
        if ok
            && self.kind == LightingSinkKind::ZoneKeyboard
            && let Some(cb) = &self.on_hardware_applied
        {
            cb(bri);
        }
        ok
    }

    fn apply_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        _random_colors: bool,
    ) -> bool {
        self.apply_resolved(
            mode_id as u8,
            color,
            speed_percent,
            brightness_percent,
            direction,
        )
    }

    fn apply_built_in_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        _random_colors: bool,
    ) -> bool {
        let Some(bi) = built_in_from_i32(mode_id) else {
            return false;
        };
        self.apply_built_in_hardware_effect(bi, color, speed_percent, brightness_percent, direction)
    }
}

// ── 4. DarfonCoverLogoDevice ──────────────────────────────────────────────────

struct DarfonInner {
    transport: Box<dyn HidReportTransport>,
    report_buffer: [u8; DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH],
    secondary_buffer: [u8; DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH],
    static_header_synced: bool,
    last_static_brightness: u8,
    last_error: Option<String>,
}

/// Direct HID transport for the 3-segment Darfon USB Cover Logo (`0D62:BA51`).
/// Reuses [`DarfonCoverLogoProtocol`] checksummed 9-byte report builders.
pub struct DarfonCoverLogoDevice {
    pub id: String,
    pub name: &'static str,
    timing: Arc<dyn DeviceTiming>,
    reset_pending: AtomicBool,
    inner: DeviceState<DarfonInner>,
}

impl fmt::Debug for DarfonCoverLogoDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DarfonCoverLogoDevice")
            .field("id", &self.id)
            .field("led_count", &DarfonCoverLogoProtocol::SEGMENT_COUNT)
            .finish_non_exhaustive()
    }
}

impl DarfonCoverLogoDevice {
    pub fn new(path: impl Into<String>, transport: Box<dyn HidReportTransport>) -> Self {
        Self::with_timing(path, transport, default_timing())
    }

    fn with_timing(
        path: impl Into<String>,
        transport: Box<dyn HidReportTransport>,
        timing: Arc<dyn DeviceTiming>,
    ) -> Self {
        Self {
            id: path.into(),
            name: "Cover Logo",
            timing,
            reset_pending: AtomicBool::new(true),
            inner: DeviceState::new(DarfonInner {
                transport,
                report_buffer: [0u8; DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH],
                secondary_buffer: [0u8; DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH],
                static_header_synced: false,
                last_static_brightness: 0,
                last_error: None,
            }),
        }
    }

    pub const fn led_count(&self) -> usize {
        DarfonCoverLogoProtocol::SEGMENT_COUNT
    }

    pub fn last_error(&self) -> Option<String> {
        self.inner.acquire().ok()?.last_error.clone()
    }

    /// Discovers standalone Darfon USB cover logos (`0D62:BA51`, `A00A`, `A01A`, `A54A`, `A56A`).
    /// Skips a PID when a HID Keyboard collection is also present on that PID (e.g. `0D62:BA51` keyboard).
    pub fn discover_with_opener(
        opener: &dyn HidTransportOpener,
        hid_paths: &[String],
    ) -> Vec<Self> {
        Self::discover_with_timing(opener, hid_paths, default_timing())
    }

    pub fn discover_with_timing(
        opener: &dyn HidTransportOpener,
        hid_paths: &[String],
        timing: Arc<dyn DeviceTiming>,
    ) -> Vec<Self> {
        let mut devices = Vec::new();
        for path in hid_paths {
            if !contains_ci(path, "vid_0d62") {
                continue;
            }
            let pid_matches_path = DarfonCoverLogoProtocol::COVER_LOGO_PRODUCT_IDS
                .iter()
                .any(|pid| contains_ci(path, &format!("pid_{pid:04x}")));
            if !pid_matches_path {
                continue;
            }
            let Ok(Some(meta)) = opener.inspect_collection(path) else {
                continue;
            };
            if meta.vendor_id != DarfonCoverLogoProtocol::VENDOR_ID
                || !DarfonCoverLogoProtocol::is_cover_logo_product(meta.product_id)
                || meta.usage_page != DarfonCoverLogoProtocol::USAGE_PAGE
                || meta.output_report_len != 65
                || meta.feature_report_len != DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH
            {
                continue;
            }
            let vid_pid_frag = format!("vid_0d62&pid_{:04x}", meta.product_id);
            if has_hid_keyboard_collection(opener, hid_paths, &vid_pid_frag) {
                continue;
            }
            if let Ok(transport) = opener.open_collection(path, true) {
                devices.push(Self::with_timing(path.clone(), transport, timing.clone()));
            }
        }
        devices
    }

    // DarfonUSBController 5.2.109 initializes the output collection before
    // feature reports. Keep discovery and resume notification write-free.
    fn ensure_initialized(&self, inner: &mut DarfonInner) -> Result<(), LightingDeviceError> {
        if !self.reset_pending.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        inner.static_header_synced = false;
        let started = self.timing.now_ms();
        if let Err(e) = write_initialization_report(inner.transport.as_mut()).and_then(|()| {
            self.inner
                .cancellation
                .pace(self.timing.as_ref(), started, 2)
        }) {
            self.reset_pending.store(true, Ordering::Release);
            inner.last_error = Some(e.to_string());
            return Err(e);
        }
        Ok(())
    }

    fn write_static_report(
        &self,
        inner: &mut DarfonInner,
        report: [u8; DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH],
    ) -> Result<(), LightingDeviceError> {
        self.inner.cancellation.check()?;
        // Matches published PreySense v3.4.8.5: zero unconditional per-report sleep on
        // Darfon Cover Logo streaming so updates run completion-driven up to 60 FPS.
        if let Err(e) = inner.transport.set_feature(&report) {
            inner.static_header_synced = false;
            inner.last_error = Some(e.to_string());
            return Err(e);
        }
        inner.report_buffer = report;
        Ok(())
    }

    pub fn apply_packed_bbggrr_colors(
        &self,
        colors: &[u32],
        brightness: u8,
        force_header: bool,
    ) -> Result<(), LightingDeviceError> {
        if colors.is_empty() {
            return Err(LightingDeviceError::InvalidArgument(
                "at least one segment color required".into(),
            ));
        }
        let mut inner = self.inner.acquire()?;
        let clamped = brightness.min(100);
        self.ensure_initialized(&mut inner)?;
        if force_header || !inner.static_header_synced || inner.last_static_brightness != clamped {
            let mut report = inner.report_buffer;
            DarfonCoverLogoProtocol::write_brightness_report(&mut report, clamped)
                .map_err(LightingDeviceError::Protocol)?;
            self.write_static_report(&mut inner, report)?;
            inner.static_header_synced = true;
            inner.last_static_brightness = clamped;
        }
        for i in 0..DarfonCoverLogoProtocol::SEGMENT_COUNT {
            let packed = colors.get(i).copied().unwrap_or(colors[0]);
            let (mut r, mut g, mut b) = unpack_bbggrr(packed);
            if clamped == 0 {
                r = 0;
                g = 0;
                b = 0;
            }
            let mut report = inner.report_buffer;
            DarfonCoverLogoProtocol::write_segment_color_report(
                &mut report,
                (i + 1) as u8,
                r,
                g,
                b,
            )
            .map_err(LightingDeviceError::Protocol)?;
            self.write_static_report(&mut inner, report)?;
        }
        inner.last_error = None;
        Ok(())
    }

    pub fn apply_uniform_color(
        &self,
        red: u8,
        green: u8,
        blue: u8,
        brightness: u8,
        force_header: bool,
    ) -> Result<(), LightingDeviceError> {
        let packed = LightingSinkHelpers::pack_bbggrr(LightingRgb::new(red, green, blue));
        self.apply_packed_bbggrr_colors(
            &[packed; DarfonCoverLogoProtocol::SEGMENT_COUNT],
            brightness,
            force_header,
        )
    }

    pub fn apply_mode(
        &self,
        mode: u8,
        brightness: u8,
        red: u8,
        green: u8,
        blue: u8,
    ) -> Result<(), LightingDeviceError> {
        if mode == DarfonCoverLogoProtocol::MODE_STATIC {
            return self.apply_uniform_color(red, green, blue, brightness, true);
        }
        let mut inner = self.inner.acquire()?;
        inner.static_header_synced = false;
        let mut first = inner.report_buffer;
        let mut second = inner.secondary_buffer;
        DarfonCoverLogoProtocol::write_mode_reports(mode, brightness, &mut first, &mut second)
            .map_err(LightingDeviceError::Protocol)?;
        self.write_mode_pair_locked(&mut inner, mode, first, second)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_mode_with_params(
        &self,
        mode: u8,
        brightness: u8,
        speed: u8,
        direction: u8,
        random_colors: bool,
        red: u8,
        green: u8,
        blue: u8,
    ) -> Result<(), LightingDeviceError> {
        if mode == DarfonCoverLogoProtocol::MODE_STATIC {
            return self.apply_uniform_color(red, green, blue, brightness, true);
        }
        let mut inner = self.inner.acquire()?;
        inner.static_header_synced = false;
        let mut first = inner.report_buffer;
        let mut second = inner.secondary_buffer;
        DarfonCoverLogoProtocol::write_mode_reports_with_params(
            mode,
            brightness,
            speed,
            direction,
            random_colors,
            red,
            green,
            blue,
            &mut first,
            &mut second,
        )
        .map_err(LightingDeviceError::Protocol)?;
        self.write_mode_pair_locked(&mut inner, mode, first, second)
    }

    fn write_mode_pair_locked(
        &self,
        inner: &mut DarfonInner,
        mode: u8,
        first: [u8; DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH],
        second: [u8; DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH],
    ) -> Result<(), LightingDeviceError> {
        self.ensure_initialized(inner)?;
        let delay_ms = DarfonCoverLogoProtocol::mode_inter_report_delay_ms(mode);
        let started = self.timing.now_ms();
        if let Err(e) = inner
            .transport
            .set_feature(&first)
            .and_then(|()| {
                self.inner
                    .cancellation
                    .pace(self.timing.as_ref(), started, delay_ms)
            })
            .and_then(|()| inner.transport.set_feature(&second))
        {
            inner.last_error = Some(e.to_string());
            return Err(e);
        }
        inner.report_buffer = first;
        inner.secondary_buffer = second;
        inner.last_error = None;
        Ok(())
    }

    pub fn apply_off(&self) -> Result<(), LightingDeviceError> {
        self.apply_uniform_color(0, 0, 0, 0, true)
    }

    /// Reinitialize on the next write and invalidate the cached static header.
    pub fn reset_session_state(&self) {
        self.reset_pending.store(true, Ordering::Release);
    }

    pub fn dispose(&self) {
        let Some(mut inner) = self.inner.close() else {
            return;
        };
        inner.transport.close();
    }
}

/// [`LightingTransportSink`] adapter over [`DarfonCoverLogoDevice`] (60 FPS cap).
pub struct DarfonCoverLogoSink {
    device: Arc<DarfonCoverLogoDevice>,
    device_id: String,
    leds_scratch: [LightingRgb; DarfonCoverLogoProtocol::SEGMENT_COUNT],
    packed_scratch: [u32; DarfonCoverLogoProtocol::SEGMENT_COUNT],
}

impl fmt::Debug for DarfonCoverLogoSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DarfonCoverLogoSink")
            .field("device_id", &self.device_id)
            .finish()
    }
}

impl DarfonCoverLogoSink {
    pub fn new(device: Arc<DarfonCoverLogoDevice>) -> Self {
        let device_id = format!("usb:{}", stable_id_hex16(&device.id));
        Self {
            device,
            device_id,
            leds_scratch: [LightingRgb::BLACK; DarfonCoverLogoProtocol::SEGMENT_COUNT],
            packed_scratch: [0u32; DarfonCoverLogoProtocol::SEGMENT_COUNT],
        }
    }
}

impl LightingTransportSink for DarfonCoverLogoSink {
    fn device_id(&self) -> &str {
        &self.device_id
    }

    fn kind(&self) -> LightingSinkKind {
        LightingSinkKind::CoverLogo
    }

    fn led_count(&self) -> usize {
        DarfonCoverLogoProtocol::SEGMENT_COUNT
    }

    fn max_target_fps(&self) -> u32 {
        HID_BAR_LOGO_MAX_FPS
    }

    fn supports_hardware_effects(&self) -> bool {
        true
    }

    fn apply_frame(&mut self, frame_cells: &[LightingRgb], brightness_percent: u8) -> bool {
        FrameProjection::project_to_leds(
            frame_cells,
            LightingSinkKind::CoverLogo,
            &mut self.leds_scratch,
        );
        for (dst, &c) in self.packed_scratch.iter_mut().zip(&self.leds_scratch) {
            *dst = LightingSinkHelpers::pack_bbggrr(c);
        }
        self.device
            .apply_packed_bbggrr_colors(&self.packed_scratch, brightness_percent.min(100), false)
            .is_ok()
    }

    fn apply_static(&mut self, led_colors: &[LightingRgb], brightness_percent: u8) -> bool {
        if led_colors.is_empty() {
            return false;
        }
        for (i, dst) in self
            .packed_scratch
            .iter_mut()
            .enumerate()
            .take(DarfonCoverLogoProtocol::SEGMENT_COUNT)
        {
            let c = led_colors.get(i).copied().unwrap_or(led_colors[0]);
            *dst = LightingSinkHelpers::pack_bbggrr(c);
        }
        self.device
            .apply_packed_bbggrr_colors(&self.packed_scratch, brightness_percent.min(100), true)
            .is_ok()
    }

    fn apply_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        random_colors: bool,
    ) -> bool {
        let mode = match mode_id {
            x if x == DarfonCoverLogoProtocol::MODE_OFF as i32 => DarfonCoverLogoProtocol::MODE_OFF,
            x if x == DarfonCoverLogoProtocol::MODE_STATIC as i32 => {
                DarfonCoverLogoProtocol::MODE_STATIC
            }
            x if x == DarfonCoverLogoProtocol::MODE_BREATHING as i32 => {
                DarfonCoverLogoProtocol::MODE_BREATHING
            }
            x if x == DarfonCoverLogoProtocol::MODE_WAVE as i32 => {
                DarfonCoverLogoProtocol::MODE_WAVE
            }
            _ => DarfonCoverLogoProtocol::MODE_NEON,
        };
        if mode == DarfonCoverLogoProtocol::MODE_STATIC {
            return self
                .device
                .apply_uniform_color(color.r, color.g, color.b, brightness_percent.min(100), true)
                .is_ok();
        }
        let speed = LightingModeInfo::native_speed(speed_percent as i32, 1, 5) as u8;
        let dir = if mode == DarfonCoverLogoProtocol::MODE_WAVE && direction == 0 {
            3
        } else {
            direction.clamp(0, 7) as u8
        };
        let use_random = random_colors
            || matches!(
                mode,
                DarfonCoverLogoProtocol::MODE_WAVE | DarfonCoverLogoProtocol::MODE_NEON
            );
        self.device
            .apply_mode_with_params(
                mode,
                brightness_percent.min(100),
                speed,
                dir,
                use_random,
                color.r,
                color.g,
                color.b,
            )
            .is_ok()
    }

    fn apply_built_in_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        random_colors: bool,
    ) -> bool {
        let Some(bi) = built_in_from_i32(mode_id) else {
            return false;
        };
        let mapped = LightingSinkHelpers::map_built_in_to_cover_logo_mode(bi) as i32;
        self.apply_hardware_effect(
            mapped,
            color,
            speed_percent,
            brightness_percent,
            direction,
            random_colors,
        )
    }
}

// ── 4b. DarfonLightbarDevice (MilkyWay & InfiniteRing) ───────────────────────

struct DarfonLightbarInner {
    transport: Box<dyn HidReportTransport>,
    first_buffer: [u8; DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH],
    second_buffer: [u8; DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH],
    last_error: Option<String>,
}

/// Direct HID transport for Darfon MilkyWay Lightbar (`0D62:A00A, A01A, A54A, A56A`, target `0x05`)
/// and InfiniteRing (`0D62:A20A, A21A, A55A`, target `0x00`) 2-LED auxiliary lightbars.
pub struct DarfonLightbarDevice {
    pub id: String,
    pub path: String,
    pub product_id: u16,
    pub kind: DarfonLightbarKind,
    pub name: &'static str,
    timing: Arc<dyn DeviceTiming>,
    reset_pending: AtomicBool,
    inner: DeviceState<DarfonLightbarInner>,
}

impl fmt::Debug for DarfonLightbarDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DarfonLightbarDevice")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("product_id", &format_args!("0x{:04X}", self.product_id))
            .field("led_count", &self.kind.led_count())
            .finish_non_exhaustive()
    }
}

impl DarfonLightbarDevice {
    pub fn with_timing(
        path: impl Into<String>,
        product_id: u16,
        kind: DarfonLightbarKind,
        transport: Box<dyn HidReportTransport>,
        timing: Arc<dyn DeviceTiming>,
    ) -> Self {
        let path = path.into();
        let id = format!("{}:{}", kind.id_prefix(), stable_id_hex16(&path));
        Self {
            id,
            path,
            product_id,
            kind,
            name: kind.display_name(),
            timing,
            reset_pending: AtomicBool::new(true),
            inner: DeviceState::new(DarfonLightbarInner {
                transport,
                first_buffer: [0u8; DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH],
                second_buffer: [0u8; DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH],
                last_error: None,
            }),
        }
    }

    pub const fn led_count(&self) -> usize {
        self.kind.led_count()
    }

    pub fn last_error(&self) -> Option<String> {
        self.inner.acquire().ok()?.last_error.clone()
    }

    /// Discovers verified Darfon MilkyWay (`0D62:A00A, A01A, A54A, A56A`) and
    /// InfiniteRing (`0D62:A20A, A21A, A55A`) lightbars on UsagePage `0xFF01`.
    pub fn discover_with_timing(
        opener: &dyn HidTransportOpener,
        hid_paths: &[String],
        timing: Arc<dyn DeviceTiming>,
    ) -> Vec<Self> {
        let mut devices = Vec::new();
        for path in hid_paths {
            if !contains_ci(path, "vid_0d62") {
                continue;
            }
            let pid_matches_path = DarfonCoverLogoProtocol::MILKYWAY_PRODUCT_IDS
                .iter()
                .chain(DarfonCoverLogoProtocol::INFINITE_RING_PRODUCT_IDS.iter())
                .any(|pid| contains_ci(path, &format!("pid_{pid:04x}")));
            if !pid_matches_path {
                continue;
            }
            let Ok(Some(meta)) = opener.inspect_collection(path) else {
                continue;
            };
            let Some(kind) = DarfonCoverLogoProtocol::lightbar_kind_for_product(meta.product_id)
            else {
                continue;
            };
            if meta.vendor_id != DarfonCoverLogoProtocol::VENDOR_ID
                || meta.usage_page != DarfonCoverLogoProtocol::USAGE_PAGE
                || meta.output_report_len != 65
                || meta.feature_report_len != DarfonCoverLogoProtocol::FEATURE_REPORT_LENGTH
            {
                continue;
            }
            if let Ok(transport) = opener.open_collection(path, true) {
                devices.push(Self::with_timing(
                    path.clone(),
                    meta.product_id,
                    kind,
                    transport,
                    timing.clone(),
                ));
            }
        }
        devices
    }

    fn ensure_initialized(
        &self,
        inner: &mut DarfonLightbarInner,
    ) -> Result<(), LightingDeviceError> {
        if !self.reset_pending.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let started = self.timing.now_ms();
        if let Err(e) = write_initialization_report(inner.transport.as_mut()).and_then(|()| {
            self.inner
                .cancellation
                .pace(self.timing.as_ref(), started, 2)
        }) {
            self.reset_pending.store(true, Ordering::Release);
            inner.last_error = Some(e.to_string());
            return Err(e);
        }
        Ok(())
    }

    /// Sends the OEM 4-report `SendColors` sequence (`20 ms` after brightness, `20 ms` after `0x3A`).
    pub fn apply_uniform_color(
        &self,
        red: u8,
        green: u8,
        blue: u8,
        brightness: u8,
    ) -> Result<(), LightingDeviceError> {
        let mut inner = self.inner.acquire()?;
        self.ensure_initialized(&mut inner)?;
        let reports = DarfonLightbarProtocol::build_color_reports(
            self.kind,
            brightness.min(100),
            red,
            green,
            blue,
        );
        for (idx, report) in reports.iter().enumerate() {
            let started = self.timing.now_ms();
            if let Err(e) = inner.transport.set_feature(report) {
                inner.last_error = Some(e.to_string());
                return Err(e);
            }
            if (idx == 1 || idx == 2)
                && let Err(e) = self.inner.cancellation.pace(
                    self.timing.as_ref(),
                    started,
                    DarfonLightbarProtocol::SEND_COLORS_STEP_DELAY_MS,
                )
            {
                inner.last_error = Some(e.to_string());
                return Err(e);
            }
        }
        inner.last_error = None;
        Ok(())
    }

    /// Sends the OEM 2-report `SetMode` sequence (`15 ms` between `0x14` and `0x08`).
    #[allow(clippy::too_many_arguments)]
    pub fn apply_mode(
        &self,
        wire_mode: u8,
        brightness: u8,
        speed: u8,
        direction: u8,
        random_colors: bool,
        red: u8,
        green: u8,
        blue: u8,
    ) -> Result<(), LightingDeviceError> {
        if wire_mode == DarfonLightbarProtocol::MODE_STATIC {
            return self.apply_uniform_color(red, green, blue, brightness);
        }
        let mut inner = self.inner.acquire()?;
        let mut first = inner.first_buffer;
        let mut second = inner.second_buffer;
        DarfonLightbarProtocol::write_mode_reports(
            self.kind,
            wire_mode,
            brightness,
            speed,
            direction,
            random_colors,
            red,
            green,
            blue,
            &mut first,
            &mut second,
        )
        .map_err(LightingDeviceError::Protocol)?;
        self.ensure_initialized(&mut inner)?;
        let started = self.timing.now_ms();
        if let Err(e) = inner
            .transport
            .set_feature(&first)
            .and_then(|()| {
                self.inner.cancellation.pace(
                    self.timing.as_ref(),
                    started,
                    DarfonLightbarProtocol::SET_MODE_INTER_REPORT_DELAY_MS,
                )
            })
            .and_then(|()| inner.transport.set_feature(&second))
        {
            inner.last_error = Some(e.to_string());
            return Err(e);
        }
        inner.first_buffer = first;
        inner.second_buffer = second;
        inner.last_error = None;
        Ok(())
    }

    pub fn apply_off(&self) -> Result<(), LightingDeviceError> {
        self.apply_mode(DarfonLightbarProtocol::MODE_OFF, 0, 3, 0, false, 0, 0, 0)
    }

    pub fn reset_session_state(&self) {
        self.reset_pending.store(true, Ordering::Release);
    }

    pub fn dispose(&self) {
        let Some(mut inner) = self.inner.close() else {
            return;
        };
        inner.transport.close();
    }
}

/// Builds the Darfon MilkyWay / InfiniteRing mode list matching `DarfonUSBController.dll`.
pub fn build_darfon_lightbar_modes() -> Vec<LightingModeInfo> {
    vec![
        LightingModeInfo {
            value: ModeKeyLighting::FOLLOW_OPERATING_MODE,
            name: "Mode".into(),
            supports_speed: false,
            supports_color: true,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 5,
            direction_flags: 0,
            default_direction: 0,
        },
        LightingModeInfo {
            value: DarfonLightbarProtocol::MODE_STATIC as i32,
            name: "Static".into(),
            supports_speed: false,
            supports_color: true,
            supports_random_colors: false,
            speed_min: 1,
            speed_max: 5,
            direction_flags: 0,
            default_direction: 0,
        },
        LightingModeInfo {
            value: DarfonLightbarProtocol::MODE_BREATHING as i32,
            name: "Breathing".into(),
            supports_speed: true,
            supports_color: true,
            supports_random_colors: true,
            speed_min: 1,
            speed_max: 5,
            direction_flags: 0,
            default_direction: 0,
        },
        LightingModeInfo {
            value: DarfonLightbarProtocol::MODE_ROWWAVE as i32,
            name: "Wave".into(),
            supports_speed: true,
            supports_color: true,
            supports_random_colors: true,
            speed_min: 1,
            speed_max: 5,
            direction_flags: 0x02,
            default_direction: 0,
        },
        LightingModeInfo {
            value: DarfonLightbarProtocol::MODE_SNAKE as i32,
            name: "Snake".into(),
            supports_speed: true,
            supports_color: true,
            supports_random_colors: true,
            speed_min: 1,
            speed_max: 5,
            direction_flags: 0x02,
            default_direction: 0,
        },
        LightingModeInfo {
            value: DarfonLightbarProtocol::MODE_DAZZLING as i32,
            name: "Dazzling".into(),
            supports_speed: true,
            supports_color: false,
            supports_random_colors: true,
            speed_min: 1,
            speed_max: 5,
            direction_flags: 0,
            default_direction: 0,
        },
    ]
}

/// [`LightingTransportSink`] adapter over [`DarfonLightbarDevice`] (60 FPS cap).
pub struct DarfonLightbarSink {
    device: Arc<DarfonLightbarDevice>,
    leds_scratch: [LightingRgb; 2],
}

impl fmt::Debug for DarfonLightbarSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DarfonLightbarSink")
            .field("device_id", &self.device.id)
            .field("kind", &self.device.kind)
            .finish()
    }
}

impl DarfonLightbarSink {
    pub fn new(device: Arc<DarfonLightbarDevice>) -> Self {
        Self {
            device,
            leds_scratch: [LightingRgb::BLACK; 2],
        }
    }
}

impl LightingTransportSink for DarfonLightbarSink {
    fn device_id(&self) -> &str {
        &self.device.id
    }

    fn kind(&self) -> LightingSinkKind {
        LightingSinkKind::LightBar
    }

    fn led_count(&self) -> usize {
        self.device.led_count()
    }

    fn max_target_fps(&self) -> u32 {
        HID_BAR_LOGO_MAX_FPS
    }

    fn supports_hardware_effects(&self) -> bool {
        true
    }

    fn apply_frame(&mut self, frame_cells: &[LightingRgb], brightness_percent: u8) -> bool {
        FrameProjection::project_to_leds(
            frame_cells,
            LightingSinkKind::LightBar,
            &mut self.leds_scratch,
        );
        let c = self.leds_scratch[0];
        self.device
            .apply_uniform_color(c.r, c.g, c.b, brightness_percent.min(100))
            .is_ok()
    }

    fn apply_static(&mut self, led_colors: &[LightingRgb], brightness_percent: u8) -> bool {
        let Some(&c) = led_colors.first() else {
            return false;
        };
        self.device
            .apply_uniform_color(c.r, c.g, c.b, brightness_percent.min(100))
            .is_ok()
    }

    fn apply_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        random_colors: bool,
    ) -> bool {
        let wire_mode = mode_id.clamp(0, 0xFF) as u8;
        let speed = LightingModeInfo::native_speed(speed_percent as i32, 1, 5) as u8;
        let dir = direction.clamp(0, 7) as u8;
        self.device
            .apply_mode(
                wire_mode,
                brightness_percent.min(100),
                speed,
                dir,
                random_colors,
                color.r,
                color.g,
                color.b,
            )
            .is_ok()
    }
}

// ── 5. OemUsbLightingDevice ───────────────────────────────────────────────────

fn has_hid_keyboard_collection(
    opener: &dyn HidTransportOpener,
    hid_paths: &[String],
    vid_pid_fragment: &str,
) -> bool {
    for path in hid_paths {
        if !contains_ci(path, vid_pid_fragment) {
            continue;
        }
        if let Ok(Some(meta)) = opener.inspect_collection(path)
            && meta.usage_page == 0x0001
            && meta.usage == 0x0006
        {
            return true;
        }
    }
    false
}

struct OemUsbInner {
    transport: Box<dyn HidReportTransport>,
    frame_buffer: [u8; 512],
    output_buffer: [u8; 65],
    feature_buffer: [u8; 9],
    initialized: bool,
    next_mutex_lookup_ms: u64,
    mutex_blocked: bool,
    last_error: Option<String>,
}

/// Direct HID transport for recovered OEM per-key USB keyboards (Acer, Darfon, Sunrex).
/// Reuses [`OemUsbLightingProtocol`] for all layouts, gamma, framing, and mode transfers.
pub struct OemUsbLightingDevice {
    pub id: String,
    pub name: String,
    pub family: OemUsbKeyboardFamily,
    pub product_id: u16,
    pub keys: &'static [OemUsbKey],
    opener: Option<Arc<dyn HidTransportOpener>>,
    timing: Arc<dyn DeviceTiming>,
    mutex_name: String,
    reset_pending: AtomicBool,
    inner: DeviceState<OemUsbInner>,
}

impl fmt::Debug for OemUsbLightingDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OemUsbLightingDevice")
            .field("id", &self.id)
            .field("family", &self.family)
            .field("product_id", &format_args!("0x{:04X}", self.product_id))
            .field("key_count", &self.keys.len())
            .finish_non_exhaustive()
    }
}

impl OemUsbLightingDevice {
    const ACER_VENDOR_ID: u16 = 0x04F2;
    const MUTEX_RETRY_COOLDOWN_MS: u64 = 2000;
    const MUTEX_WAIT_TIMEOUT: Duration = Duration::from_millis(500);

    pub fn new(
        path: impl Into<String>,
        transport: Box<dyn HidReportTransport>,
        family: OemUsbKeyboardFamily,
        product_id: u16,
        opener: Option<Arc<dyn HidTransportOpener>>,
        timing: Option<Arc<dyn DeviceTiming>>,
    ) -> Result<Self, LightingDeviceError> {
        let keys = OemUsbLightingProtocol::get_keys(family, product_id)
            .map_err(LightingDeviceError::Unsupported)?;
        let _max_index = keys.iter().map(|k| k.index).max().unwrap_or(0).max(0) as usize;
        Ok(Self {
            id: path.into(),
            name: format!("{} USB keyboard ({product_id:04X})", family.as_str()),
            family,
            product_id,
            keys,
            opener,
            timing: timing.unwrap_or_else(default_timing),
            mutex_name: format!(
                "Global\\ECHIDFeatureVID_{:04X}&PID_{product_id:04X}",
                Self::ACER_VENDOR_ID
            ),
            reset_pending: AtomicBool::new(false),
            inner: DeviceState::new(OemUsbInner {
                transport,
                frame_buffer: [0u8; 512],
                output_buffer: [0u8; 65],
                feature_buffer: [0u8; 9],
                initialized: false,
                next_mutex_lookup_ms: 0,
                mutex_blocked: false,
                last_error: None,
            }),
        })
    }

    pub fn supported_modes(&self) -> &'static [OemUsbHardwareMode] {
        OemUsbLightingProtocol::get_supported_modes(self.family, self.product_id).unwrap_or(&[])
    }

    pub fn editor_modes(&self) -> Vec<OemUsbHardwareMode> {
        OemUsbLightingProtocol::get_editor_modes(self.family, self.product_id).unwrap_or_default()
    }

    pub fn last_error(&self) -> Option<String> {
        self.inner.acquire().ok()?.last_error.clone()
    }

    /// Reads identity and capabilities only; discovery sends zero reports.
    pub fn discover_with_opener(
        opener: Arc<dyn HidTransportOpener>,
        hid_paths: &[String],
        timing: Option<Arc<dyn DeviceTiming>>,
    ) -> Vec<Self> {
        let mut devices = Vec::new();
        let mut has_darfon_ba51_kb: Option<bool> = None;
        for path in hid_paths {
            if !contains_ci(path, "vid_04f2")
                && !contains_ci(path, "vid_0d62")
                && !contains_ci(path, "vid_05af")
            {
                continue;
            }
            let Ok(Some(meta)) = opener.inspect_collection(path) else {
                continue;
            };
            let (family, expected_page) = match meta.vendor_id {
                0x04F2 => (OemUsbKeyboardFamily::Acer, 0xFF02),
                0x0D62 => (OemUsbKeyboardFamily::Darfon, 0xFF01),
                0x05AF => (OemUsbKeyboardFamily::Sunrex, 0xFF02),
                _ => continue,
            };
            if family == OemUsbKeyboardFamily::Darfon
                && meta.product_id == DarfonCoverLogoProtocol::PRODUCT_ID
            {
                let has_kb = *has_darfon_ba51_kb.get_or_insert_with(|| {
                    has_hid_keyboard_collection(opener.as_ref(), hid_paths, "vid_0d62&pid_ba51")
                });
                if !has_kb {
                    continue;
                }
            }
            if !OemUsbLightingProtocol::is_known_product(family, meta.product_id) {
                continue;
            }
            if meta.usage_page != expected_page
                || meta.output_report_len != 65
                || meta.feature_report_len != 9
            {
                continue;
            }
            // PH16-73 Sunrex WAVE->ROWWAVE is qualified to FF02:0001 only.
            if family == OemUsbKeyboardFamily::Sunrex
                && meta.product_id == OemUsbLightingProtocol::PH1673_SUNREX_PRODUCT_ID
                && meta.usage != 0x0001
            {
                continue;
            }
            let Ok(transport) = opener.open_collection(path, true) else {
                continue;
            };
            if let Ok(dev) = Self::new(
                path.clone(),
                transport,
                family,
                meta.product_id,
                Some(Arc::clone(&opener)),
                timing.clone(),
            ) {
                devices.push(dev);
            }
        }
        devices
    }

    fn is_acer_chicony(&self) -> bool {
        self.family == OemUsbKeyboardFamily::Acer
    }

    pub fn try_read_brightness(&self) -> Option<u8> {
        if !self.is_acer_chicony() {
            return None;
        }
        let mut inner = self.inner.acquire().ok()?;
        let _mutex_guard = self.try_acquire_acer_mutex(&mut inner).ok()?;
        self.ensure_open(&mut inner).ok()?;
        let brightness = self.query_brightness(inner.transport.as_mut());
        if brightness.is_none() {
            inner.transport.close();
            inner.initialized = false;
        }
        brightness
    }

    fn query_brightness(&self, transport: &mut dyn HidReportTransport) -> Option<u8> {
        // AcerUSBController.dll 5.2.109: 20 ms wait before GetFeature across all Chicony PIDs (0117/0119/011A).
        let query = [0x00u8, 0x88, 0, 0, 0, 0, 0, 0, 0x77];
        let started = self.timing.now_ms();
        transport.set_feature(&query).ok()?;
        if self.is_acer_chicony() {
            self.inner
                .cancellation
                .pace(self.timing.as_ref(), started, 20)
                .ok()?;
        }
        let mut response = [0u8; 9];
        if transport.get_feature(&mut response).is_err() || response[1] != 0x88 {
            return None;
        }
        let sum: u32 = response[1..=7].iter().map(|&b| b as u32).sum();
        if 0xFFu8.wrapping_sub((sum & 0xFF) as u8) != response[8] {
            return None;
        }
        Some((response[5].saturating_mul(2)).min(100))
    }

    pub fn apply_colors(
        &self,
        colors: &[LightingRgb],
        brightness: u8,
    ) -> Result<(), LightingDeviceError> {
        let mut inner = self.inner.acquire()?;
        let frame_len = OemUsbLightingProtocol::fill_static_frame(
            self.family,
            self.product_id,
            colors,
            &mut inner.frame_buffer,
        )
        .map_err(LightingDeviceError::Protocol)?;
        self.write_frame_locked(&mut inner, frame_len, brightness)
    }

    /// Applies packed `0x00RRGGBB` colors without allocating or unpacking into scratch storage.
    pub fn apply_packed_rgb_colors(
        &self,
        packed_rgb: &[u32],
        brightness: u8,
    ) -> Result<(), LightingDeviceError> {
        let mut inner = self.inner.acquire()?;
        let frame_len = OemUsbLightingProtocol::fill_static_frame_packed_rgb(
            self.family,
            self.product_id,
            packed_rgb,
            &mut inner.frame_buffer,
        )
        .map_err(LightingDeviceError::Protocol)?;
        self.write_frame_locked(&mut inner, frame_len, brightness)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn try_apply_mode(
        &self,
        mode_id: u8,
        color: LightingRgb,
        brightness_percent: u8,
        speed: Option<u8>,
        direction: u8,
        random_colors: bool,
    ) -> Result<(), LightingDeviceError> {
        if mode_id == 0
            && OemUsbLightingProtocol::uses_wave_to_row_wave_translation(
                self.family,
                self.product_id,
            )
        {
            // PH16-73 OFF uses direct per-key zero-brightness transfer, not effect 00.
            return self.apply_colors(&[], 0);
        }
        let steps = OemUsbLightingProtocol::build_mode_transfer(
            self.family,
            self.product_id,
            mode_id,
            color,
            brightness_percent,
            speed,
            direction,
            random_colors,
        )
        .map_err(LightingDeviceError::Protocol)?;
        let mut inner = self.inner.acquire()?;
        let _mutex_guard = self.try_acquire_acer_mutex(&mut inner)?;
        self.ensure_initialized(&mut inner)?;
        for step in steps {
            if let Err(e) = inner.transport.set_feature(&step.report) {
                inner.last_error = Some(e.to_string());
                return Err(e);
            }
            if step.delay_after_ms != 0 {
                self.inner
                    .cancellation
                    .wait(self.timing.as_ref(), step.delay_after_ms as u64)?;
            }
        }
        inner.last_error = None;
        Ok(())
    }

    /// Marks the keyboard uninitialized so the next write re-sends the init report after sleep/resume.
    pub fn reset_session_state(&self) {
        self.reset_pending.store(true, Ordering::Release);
    }

    fn write_frame_locked(
        &self,
        inner: &mut OemUsbInner,
        frame_len: usize,
        brightness: u8,
    ) -> Result<(), LightingDeviceError> {
        let level = OemUsbLightingProtocol::map_brightness_percent(brightness);
        let _mutex_guard = self.try_acquire_acer_mutex(inner)?;
        self.ensure_initialized(inner)?;
        // Matches published PreySense v3.4.8.5 (`OemUsbLightingProtocol.cs:145`):
        // zero artificial per-frame inter-report sleeps (completion-driven 60 FPS).
        let (before_body_ms, between_writes_ms, before_commit_ms) =
            OemUsbLightingProtocol::frame_pacing_ms(self.family);
        let started = self.timing.now_ms();
        let pace = |ms: u32| {
            self.inner
                .cancellation
                .pace(self.timing.as_ref(), started, ms as u64)
        };
        inner.feature_buffer = OemUsbLightingProtocol::BEGIN_FEATURE_REPORT;
        let begin = inner.feature_buffer;
        if let Err(e) = inner.transport.set_feature(&begin) {
            inner.last_error = Some(e.to_string());
            return Err(e);
        }
        pace(before_body_ms)?;
        let mut offset = 0usize;
        while offset < frame_len {
            let count = 64.min(frame_len - offset);
            inner.output_buffer.fill(0);
            inner.output_buffer[1..1 + count]
                .copy_from_slice(&inner.frame_buffer[offset..offset + count]);
            let written = inner.transport.write_output(&inner.output_buffer);
            match written {
                Ok(n) if n == inner.output_buffer.len() => {}
                Ok(n) => {
                    let err = LightingDeviceError::Io(format!(
                        "USB output report short write ({n}/{} bytes).",
                        inner.output_buffer.len()
                    ));
                    inner.last_error = Some(err.to_string());
                    return Err(err);
                }
                Err(e) => {
                    inner.last_error = Some(e.to_string());
                    return Err(e);
                }
            }
            pace(between_writes_ms)?;
            offset += 64;
        }
        pace(before_commit_ms)?;
        let mut commit = inner.feature_buffer;
        OemUsbLightingProtocol::write_commit_feature_report(level, &mut commit)
            .map_err(LightingDeviceError::Protocol)?;
        inner.feature_buffer = commit;
        if let Err(e) = inner.transport.set_feature(&commit) {
            inner.last_error = Some(e.to_string());
            return Err(e);
        }
        inner.last_error = None;
        Ok(())
    }

    fn ensure_open(&self, inner: &mut OemUsbInner) -> Result<(), LightingDeviceError> {
        self.inner.cancellation.check()?;
        if self.is_acer_chicony() && inner.transport.is_closed() {
            let opener = self
                .opener
                .as_ref()
                .ok_or(LightingDeviceError::Closed("OemUsbLightingDevice"))?;
            inner.transport = opener.open_collection(&self.id, true)?;
            inner.initialized = false;
            self.inner.cancellation.check()?;
        }
        Ok(())
    }

    fn ensure_initialized(&self, inner: &mut OemUsbInner) -> Result<(), LightingDeviceError> {
        self.ensure_open(inner)?;
        if !inner.initialized {
            if let Err(e) = write_initialization_report(inner.transport.as_mut()) {
                inner.last_error = Some(e.to_string());
                return Err(e);
            }
            self.inner.cancellation.wait(self.timing.as_ref(), 2)?;
            inner.initialized = true;
        }
        Ok(())
    }

    fn try_acquire_acer_mutex(
        &self,
        inner: &mut OemUsbInner,
    ) -> Result<Option<Box<dyn std::any::Any>>, LightingDeviceError> {
        if self.reset_pending.swap(false, Ordering::AcqRel) {
            inner.initialized = false;
            inner.next_mutex_lookup_ms = 0;
        }
        if self.family != OemUsbKeyboardFamily::Acer {
            return Ok(None);
        }
        let Some(opener) = &self.opener else {
            return Ok(None);
        };
        let now = self.timing.now_ms();
        if now < inner.next_mutex_lookup_ms {
            return if inner.mutex_blocked {
                Err(LightingDeviceError::Busy(
                    "Acer USB lighting mutex unavailable.".into(),
                ))
            } else {
                Ok(None)
            };
        }
        match opener.acquire_vendor_mutex(&self.mutex_name, Self::MUTEX_WAIT_TIMEOUT) {
            Ok(guard) => {
                inner.mutex_blocked = false;
                if guard.is_none() {
                    inner.next_mutex_lookup_ms = now.saturating_add(Self::MUTEX_RETRY_COOLDOWN_MS);
                }
                Ok(guard)
            }
            Err(e) => {
                // A denied, abandoned or busy mutex is never equivalent to absence.
                inner.mutex_blocked = true;
                inner.initialized = false;
                inner.next_mutex_lookup_ms = self
                    .timing
                    .now_ms()
                    .saturating_add(Self::MUTEX_RETRY_COOLDOWN_MS);
                inner.last_error = Some(e.to_string());
                Err(e)
            }
        }
    }

    pub fn dispose(&self) {
        let Some(mut inner) = self.inner.close() else {
            return;
        };
        inner.transport.close();
    }
}

fn write_initialization_report(
    transport: &mut dyn HidReportTransport,
) -> Result<(), LightingDeviceError> {
    let report = OemUsbLightingProtocol::build_initialization_report();
    let written = transport.write_output(&report)?;
    if written != report.len() {
        return Err(LightingDeviceError::Io(format!(
            "USB output report short write ({written}/{} bytes).",
            report.len()
        )));
    }
    Ok(())
}

/// [`LightingTransportSink`] adapter over [`OemUsbLightingDevice`] (60 FPS, zero hot-path allocs).
pub struct OemUsbPerKeySink {
    device: Arc<OemUsbLightingDevice>,
    device_id: String,
    led_count: usize,
    oem_to_frame_cell: Vec<i32>,
    oem_buffer: Vec<LightingRgb>,
}

impl fmt::Debug for OemUsbPerKeySink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OemUsbPerKeySink")
            .field("device_id", &self.device_id)
            .field("led_count", &self.led_count)
            .finish()
    }
}

impl OemUsbPerKeySink {
    pub fn new(device: Arc<OemUsbLightingDevice>) -> Self {
        let device_id = format!("usb:{}", stable_id_hex16(&device.id));
        let max_index = device
            .keys
            .iter()
            .map(|k| k.index)
            .max()
            .unwrap_or(0)
            .max(0) as usize;
        let led_count = max_index + 1;
        let oem_to_frame_cell = OemKeyBridge::build_oem_index_to_frame_cell_map(
            device.keys.iter().map(|k| (k.index, k.name.as_str())),
            led_count,
        );
        let len = oem_to_frame_cell.len();
        Self {
            device,
            device_id,
            led_count,
            oem_to_frame_cell,
            oem_buffer: vec![LightingRgb::BLACK; len],
        }
    }

    pub fn apply_built_in_hardware_effect(
        &mut self,
        effect: BuiltInEffect,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        random_colors: bool,
    ) -> bool {
        if effect == BuiltInEffect::Static {
            self.oem_buffer.fill(color);
            return self
                .device
                .apply_colors(&self.oem_buffer, brightness_percent.min(100))
                .is_ok();
        }
        let target_key = format!("{effect:?}").to_ascii_lowercase();
        let modes = self.device.editor_modes();
        let Some(mode) = modes
            .iter()
            .find(|m| OemUsbLightingProtocol::effect_key(&m.name) == target_key)
        else {
            return false;
        };
        self.apply_hardware_effect(
            mode.id as i32,
            color,
            speed_percent,
            brightness_percent,
            direction,
            random_colors,
        )
    }
}

impl LightingTransportSink for OemUsbPerKeySink {
    fn device_id(&self) -> &str {
        &self.device_id
    }

    fn kind(&self) -> LightingSinkKind {
        LightingSinkKind::PerKeyKeyboard
    }

    fn led_count(&self) -> usize {
        self.led_count
    }

    fn max_target_fps(&self) -> u32 {
        USB_PER_KEY_MAX_FPS
    }

    fn supports_hardware_effects(&self) -> bool {
        true
    }

    fn apply_frame(&mut self, frame_cells: &[LightingRgb], brightness_percent: u8) -> bool {
        OemKeyBridge::map_frame_to_oem_buffer(
            frame_cells,
            &self.oem_to_frame_cell,
            &mut self.oem_buffer,
        );
        self.device
            .apply_colors(&self.oem_buffer, brightness_percent.min(100))
            .is_ok()
    }

    fn apply_static(&mut self, led_colors: &[LightingRgb], brightness_percent: u8) -> bool {
        if led_colors.is_empty() {
            return false;
        }
        if led_colors.len() == 1 {
            self.oem_buffer.fill(led_colors[0]);
        } else {
            let count = led_colors.len().min(self.oem_buffer.len());
            self.oem_buffer[..count].copy_from_slice(&led_colors[..count]);
            if count < self.oem_buffer.len() {
                self.oem_buffer[count..].fill(LightingRgb::BLACK);
            }
        }
        self.device
            .apply_colors(&self.oem_buffer, brightness_percent.min(100))
            .is_ok()
    }

    fn apply_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        random_colors: bool,
    ) -> bool {
        let logical = OemUsbLightingProtocol::normalize_logical_mode_id(
            self.device.family,
            self.device.product_id,
            mode_id as u8,
        );
        let modes = self.device.editor_modes();
        let Some(mode) = modes.iter().find(|m| m.id == logical) else {
            return false;
        };
        let speed =
            LightingModeInfo::native_speed(speed_percent as i32, mode.speed_min, mode.speed_max)
                as u8;
        let safe_dir = if mode.supports_direction() {
            direction.clamp(0, 7) as u8
        } else {
            0
        };
        let safe_random = random_colors && mode.supports_random_colors();
        self.device
            .try_apply_mode(
                mode.id,
                color,
                brightness_percent.min(100),
                Some(speed),
                safe_dir,
                safe_random,
            )
            .is_ok()
    }

    fn apply_built_in_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        random_colors: bool,
    ) -> bool {
        let Some(bi) = built_in_from_i32(mode_id) else {
            return false;
        };
        OemUsbPerKeySink::apply_built_in_hardware_effect(
            self,
            bi,
            color,
            speed_percent,
            brightness_percent,
            direction,
            random_colors,
        )
    }
}

// ── 6. EnekRgbClient ──────────────────────────────────────────────────────────

struct EnekInner {
    keyboard: Option<Box<dyn HidReportTransport>>,
    logo: Option<Box<dyn HidReportTransport>>,
    handles_shared: bool,
    keyboard_targets: BTreeSet<u8>,
    logo_targets: BTreeSet<u8>,
    feature_buffer: [u8; EnekRgbProtocol::REPORT_LENGTH],
    next_enumerate_ms: u64,
}

/// Direct HID client for the ENEK5130 4-zone RGB keyboard (`0x21`) and cover logo (`0x83`).
/// All operations serialize on [`transport_gate`]. Reuses [`EnekRgbProtocol`].
pub struct EnekRgbClient {
    opener: Arc<dyn HidTransportOpener>,
    timing: Arc<dyn DeviceTiming>,
    force_enumerate: AtomicBool,
    reconnect_pending: AtomicBool,
    inner: DeviceState<EnekInner>,
}

impl fmt::Debug for EnekRgbClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnekRgbClient").finish_non_exhaustive()
    }
}

impl EnekRgbClient {
    const ENUMERATE_BACKOFF_MS: u64 = 1000;

    pub fn new(opener: Arc<dyn HidTransportOpener>, timing: Option<Arc<dyn DeviceTiming>>) -> Self {
        Self {
            opener,
            timing: timing.unwrap_or_else(default_timing),
            force_enumerate: AtomicBool::new(false),
            reconnect_pending: AtomicBool::new(false),
            inner: DeviceState::new(EnekInner {
                keyboard: None,
                logo: None,
                handles_shared: false,
                keyboard_targets: BTreeSet::new(),
                logo_targets: BTreeSet::new(),
                feature_buffer: [0u8; EnekRgbProtocol::REPORT_LENGTH],
                next_enumerate_ms: 0,
            }),
        }
    }

    pub fn notify_hid_arrived(&self) {
        self.force_enumerate.store(true, Ordering::Release);
    }

    pub fn is_available(&self) -> bool {
        let Ok(_gate) = enter_gate(transport_gate()) else {
            return false;
        };
        let Ok(mut inner) = self.inner.acquire() else {
            return false;
        };
        self.ensure_open_locked(&mut inner, false, false)
    }

    pub fn is_keyboard_available(&self) -> bool {
        let Ok(_gate) = enter_gate(transport_gate()) else {
            return false;
        };
        let Ok(mut inner) = self.inner.acquire() else {
            return false;
        };
        self.ensure_open_locked(&mut inner, true, false) && has_open_handle(&inner.keyboard)
    }

    pub fn is_logo_available(&self) -> bool {
        let Ok(_gate) = enter_gate(transport_gate()) else {
            return false;
        };
        let Ok(mut inner) = self.inner.acquire() else {
            return false;
        };
        self.ensure_open_locked(&mut inner, false, true)
            && (inner.handles_shared && has_open_handle(&inner.keyboard)
                || has_open_handle(&inner.logo))
    }

    /// Closes cached handles under [`transport_gate`] so the next write reopens fresh handles (resume recovery).
    pub fn force_reconnect(&self) {
        self.reconnect_pending.store(true, Ordering::Release);
        let Ok(_gate) = enter_gate(transport_gate()) else {
            return;
        };
        let Ok(mut inner) = self.inner.acquire() else {
            return;
        };
        if self.reconnect_pending.swap(false, Ordering::AcqRel) {
            close_enek_handles(&mut inner);
        }
    }

    pub fn set_packed_zone_colors(&self, packed_colors: &[u32], brightness: u8) -> bool {
        if packed_colors.len() < 4 {
            return false;
        }
        let zones = [
            LightingRgb::new(
                packed_colors[0] as u8,
                (packed_colors[0] >> 8) as u8,
                (packed_colors[0] >> 16) as u8,
            ),
            LightingRgb::new(
                packed_colors[1] as u8,
                (packed_colors[1] >> 8) as u8,
                (packed_colors[1] >> 16) as u8,
            ),
            LightingRgb::new(
                packed_colors[2] as u8,
                (packed_colors[2] >> 8) as u8,
                (packed_colors[2] >> 16) as u8,
            ),
            LightingRgb::new(
                packed_colors[3] as u8,
                (packed_colors[3] >> 8) as u8,
                (packed_colors[3] >> 16) as u8,
            ),
        ];
        self.set_zone_colors(&zones, brightness)
    }

    pub fn set_zone_colors(&self, zones: &[LightingRgb; 4], brightness: u8) -> bool {
        let Ok(_gate) = enter_gate(transport_gate()) else {
            return false;
        };
        let Ok(mut inner) = self.inner.acquire() else {
            return false;
        };
        if !self.ensure_open_locked(&mut inner, true, false) || !has_open_handle(&inner.keyboard) {
            return false;
        }
        let reports = EnekRgbProtocol::static_zone_reports(zones, brightness);
        for report in reports {
            if !self.send_report_locked(&mut inner, EnekRgbProtocol::TARGET_KEYBOARD, &report) {
                return false;
            }
        }
        true
    }

    pub fn set_dynamic_effect(
        &self,
        mode: i32,
        color: LightingRgb,
        brightness: u8,
        speed: u8,
        direction: u8,
    ) -> Result<bool, LightingDeviceError> {
        let report =
            EnekRgbProtocol::encode_dynamic_effect(mode, color, brightness, speed, direction)
                .map_err(LightingDeviceError::InvalidArgument)?;
        let _gate = enter_gate(transport_gate())?;
        let mut inner = self.inner.acquire()?;
        if !self.ensure_open_locked(&mut inner, true, false) || !has_open_handle(&inner.keyboard) {
            return Ok(false);
        }
        Ok(self.send_report_locked(&mut inner, EnekRgbProtocol::TARGET_KEYBOARD, &report))
    }

    pub fn turn_off_backlight(&self) -> bool {
        let report = EnekRgbProtocol::encode_feature_report(
            EnekRgbProtocol::TARGET_KEYBOARD,
            EnekRgbProtocol::EFFECT_STATIC,
            0,
            0,
            0,
            0,
            0,
            0,
            0x0F,
        );
        let Ok(_gate) = enter_gate(transport_gate()) else {
            return false;
        };
        let Ok(mut inner) = self.inner.acquire() else {
            return false;
        };
        if !self.ensure_open_locked(&mut inner, true, false) || !has_open_handle(&inner.keyboard) {
            return false;
        }
        self.send_report_locked(&mut inner, EnekRgbProtocol::TARGET_KEYBOARD, &report)
    }

    pub fn set_logo_lighting(
        &self,
        mode: i32,
        color: LightingRgb,
        brightness: u8,
        speed: u8,
    ) -> bool {
        let report = EnekRgbProtocol::encode_logo_lighting(mode, color, brightness, speed);
        let Ok(_gate) = enter_gate(transport_gate()) else {
            return false;
        };
        let Ok(mut inner) = self.inner.acquire() else {
            return false;
        };
        if !self.ensure_open_locked(&mut inner, false, true) {
            return false;
        }
        self.send_report_locked(&mut inner, EnekRgbProtocol::TARGET_COVER_LOGO, &report)
    }

    fn ensure_open_locked(
        &self,
        inner: &mut EnekInner,
        require_kb: bool,
        require_logo: bool,
    ) -> bool {
        if self.reconnect_pending.swap(false, Ordering::AcqRel) {
            close_enek_handles(inner);
        }
        let kb_open = has_open_handle(&inner.keyboard);
        let logo_open = if inner.handles_shared {
            kb_open
        } else {
            has_open_handle(&inner.logo)
        };
        let need_kb = !kb_open && (require_kb || (!require_logo && !logo_open));
        let need_logo = !logo_open && (require_logo || (!require_kb && !kb_open));
        if !need_kb && !need_logo {
            return true;
        }
        let now = self.timing.now_ms();
        if !self.force_enumerate.swap(false, Ordering::AcqRel) && now < inner.next_enumerate_ms {
            return if require_kb && !require_logo {
                kb_open
            } else if require_logo && !require_kb {
                logo_open
            } else {
                kb_open || logo_open
            };
        }

        let selection = self.find_compatible_enek_devices();
        if selection.keyboard.is_none() && selection.cover_logo.is_none() {
            inner.next_enumerate_ms = now.saturating_add(Self::ENUMERATE_BACKOFF_MS);
            return if require_kb && !require_logo {
                kb_open
            } else if require_logo && !require_kb {
                logo_open
            } else {
                kb_open || logo_open
            };
        }

        let same_path = !kb_open
            && !logo_open
            && selection
                .keyboard
                .as_ref()
                .zip(selection.cover_logo.as_ref())
                .is_some_and(|(k, l)| k.path.eq_ignore_ascii_case(&l.path));

        if same_path {
            if let Some(kb) = selection.keyboard
                && let Ok(handle) = self.opener.open_collection(&kb.path, true)
            {
                inner.keyboard = Some(handle);
                inner.logo = None;
                inner.handles_shared = true;
                inner.keyboard_targets = kb.advertised_targets;
                inner.logo_targets = selection
                    .cover_logo
                    .map(|l| l.advertised_targets)
                    .unwrap_or_default();
                inner.next_enumerate_ms = 0;
                return true;
            }
        } else {
            if !kb_open
                && let Some(kb) = selection.keyboard
                && let Ok(handle) = self.opener.open_collection(&kb.path, true)
            {
                inner.keyboard = Some(handle);
                inner.keyboard_targets = kb.advertised_targets;
            }
            if !logo_open
                && let Some(logo) = selection.cover_logo
                && let Ok(handle) = self.opener.open_collection(&logo.path, true)
            {
                inner.logo = Some(handle);
                inner.logo_targets = logo.advertised_targets;
                inner.handles_shared = false;
            }
        }

        let kb_open_after = has_open_handle(&inner.keyboard);
        let logo_open_after = if inner.handles_shared {
            kb_open_after
        } else {
            has_open_handle(&inner.logo)
        };
        let missing_requested = (need_kb && !kb_open_after) || (need_logo && !logo_open_after);
        inner.next_enumerate_ms = if missing_requested {
            now.saturating_add(Self::ENUMERATE_BACKOFF_MS)
        } else {
            0
        };
        if require_kb && !require_logo {
            kb_open_after
        } else if require_logo && !require_kb {
            logo_open_after
        } else {
            kb_open_after || logo_open_after
        }
    }

    fn find_compatible_enek_devices(&self) -> EnekTargetSelection {
        let Ok(paths) = self.opener.enumerate_paths() else {
            return EnekTargetSelection {
                keyboard: None,
                cover_logo: None,
            };
        };
        let mut candidates = Vec::new();
        for path in paths {
            if !contains_ci(&path, "ENEK5130") {
                continue;
            }
            let Ok(Some(meta)) = self.opener.inspect_collection(&path) else {
                continue;
            };
            let mut advertised_targets = BTreeSet::new();
            if meta.usage_page == EnekRgbProtocol::EXPECTED_USAGE_PAGE
                && (2..=4096).contains(&meta.feature_report_len)
                && meta.has_report_a1
                && let Ok(mut probe) = self.opener.open_collection(&path, false)
            {
                let mut attr = vec![0u8; meta.feature_report_len];
                attr[0] = EnekRgbProtocol::ATTRIBUTE_REPORT_ID;
                if probe.get_feature(&mut attr).is_ok() {
                    advertised_targets = AcerHidLightingCapabilities::parse_attribute_report(&attr);
                }
            }
            candidates.push(EnekCollectionCandidate {
                path,
                usage_page: meta.usage_page,
                feature_report_byte_length: meta.feature_report_len,
                has_report_a4: meta.has_report_a4,
                advertised_targets,
            });
        }
        EnekRgbProtocol::select_target_collections(&candidates)
    }

    fn send_report_locked(
        &self,
        inner: &mut EnekInner,
        target: u8,
        report: &[u8; EnekRgbProtocol::REPORT_LENGTH],
    ) -> bool {
        let is_logo = target == EnekRgbProtocol::TARGET_COVER_LOGO;
        let targets = if is_logo {
            &inner.logo_targets
        } else {
            &inner.keyboard_targets
        };
        if !EnekRgbProtocol::is_target_supported(targets, target) {
            return false;
        }
        inner.feature_buffer = *report;
        let packet = inner.feature_buffer;
        let transport_opt = if is_logo && !inner.handles_shared {
            inner.logo.as_mut()
        } else {
            inner.keyboard.as_mut()
        };
        let Some(transport) = transport_opt else {
            return false;
        };
        if transport.is_closed() {
            return false;
        }
        if transport.set_feature(&packet).is_err() {
            close_enek_handles(inner);
            return false;
        }
        true
    }

    pub fn dispose(&self) {
        let Some(mut inner) = self.inner.close() else {
            return;
        };
        close_enek_handles(&mut inner);
    }
}

impl Drop for EnekRgbClient {
    fn drop(&mut self) {
        self.dispose();
    }
}

fn has_open_handle(slot: &Option<Box<dyn HidReportTransport>>) -> bool {
    slot.as_ref().is_some_and(|t| !t.is_closed())
}

fn close_enek_handles(inner: &mut EnekInner) {
    if let Some(mut kb) = inner.keyboard.take() {
        kb.close();
    }
    if let Some(mut logo) = inner.logo.take() {
        logo.close();
    }
    inner.handles_shared = false;
    inner.keyboard_targets.clear();
    inner.logo_targets.clear();
    inner.next_enumerate_ms = 0;
}

/// ENEK5130 4-zone HID keyboard sink capped at 60 FPS with zero per-frame allocations.
pub struct EnekZoneKeyboardSink {
    client: Arc<EnekRgbClient>,
    on_hardware_applied: Option<Arc<dyn Fn(u8) + Send + Sync>>,
    zones_scratch: [LightingRgb; 4],
}

impl fmt::Debug for EnekZoneKeyboardSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnekZoneKeyboardSink")
            .field("device_id", &"enek-keyboard")
            .finish()
    }
}

impl EnekZoneKeyboardSink {
    pub fn new(
        client: Arc<EnekRgbClient>,
        on_hardware_applied: Option<Arc<dyn Fn(u8) + Send + Sync>>,
    ) -> Self {
        Self {
            client,
            on_hardware_applied,
            zones_scratch: [LightingRgb::BLACK; 4],
        }
    }
}

impl LightingTransportSink for EnekZoneKeyboardSink {
    fn device_id(&self) -> &str {
        "enek-keyboard"
    }

    fn kind(&self) -> LightingSinkKind {
        LightingSinkKind::ZoneKeyboard
    }

    fn led_count(&self) -> usize {
        4
    }

    fn max_target_fps(&self) -> u32 {
        ENE_MAX_FPS
    }

    fn supports_hardware_effects(&self) -> bool {
        true
    }

    fn apply_frame(&mut self, frame_cells: &[LightingRgb], brightness_percent: u8) -> bool {
        crate::layouts::ZoneLayout::average_into(frame_cells, 4, &mut self.zones_scratch);
        self.client
            .set_zone_colors(&self.zones_scratch, brightness_percent.min(100))
    }

    fn apply_static(&mut self, led_colors: &[LightingRgb], brightness_percent: u8) -> bool {
        if led_colors.is_empty() {
            return false;
        }
        for (i, dst) in self.zones_scratch.iter_mut().enumerate() {
            *dst = led_colors.get(i).copied().unwrap_or(led_colors[0]);
        }
        let bri = brightness_percent.min(100);
        let ok = self.client.set_zone_colors(&self.zones_scratch, bri);
        if ok && let Some(cb) = &self.on_hardware_applied {
            cb(bri);
        }
        ok
    }

    fn apply_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        _random_colors: bool,
    ) -> bool {
        let Some(bi) = built_in_from_i32(mode_id) else {
            return false;
        };
        let legacy_mode = LightingSinkHelpers::map_built_in_to_legacy_keyboard_mode(bi) as i32;
        let bri = brightness_percent.min(100);
        if legacy_mode == 0 {
            let zones = [color; 4];
            let ok = self.client.set_zone_colors(&zones, bri);
            if ok && let Some(cb) = &self.on_hardware_applied {
                cb(bri);
            }
            return ok;
        }
        let speed = LightingSinkHelpers::to_hid_keyboard_speed(speed_percent as i32);
        let dir = AcerHidLightingProtocol::native_direction(direction.clamp(0, 5)).unwrap_or(1);
        let ok = self
            .client
            .set_dynamic_effect(legacy_mode, color, bri, speed, dir)
            .unwrap_or(false);
        if ok && let Some(cb) = &self.on_hardware_applied {
            cb(bri);
        }
        ok
    }
}

/// Fallback Cover Logo sink driving ENEK5130 target `0x83`.
pub struct EnekCoverLogoSink {
    client: Arc<EnekRgbClient>,
    single_scratch: [LightingRgb; 1],
}

impl fmt::Debug for EnekCoverLogoSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnekCoverLogoSink")
            .field("device_id", &"legacy-cover-logo")
            .finish()
    }
}

impl EnekCoverLogoSink {
    pub fn new(client: Arc<EnekRgbClient>) -> Self {
        Self {
            client,
            single_scratch: [LightingRgb::BLACK; 1],
        }
    }

    pub fn apply_built_in_hardware_effect(
        &mut self,
        effect: BuiltInEffect,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
    ) -> bool {
        let bri = brightness_percent.min(100);
        let logo_mode = LightingSinkHelpers::map_built_in_to_cover_logo_mode(effect) as i32;
        let speed = ((speed_percent.max(1) as f64) / 20.0)
            .round()
            .clamp(1.0, 5.0) as u8;
        self.client
            .set_logo_lighting(if bri == 0 { 0 } else { logo_mode }, color, bri, speed)
    }
}

impl LightingTransportSink for EnekCoverLogoSink {
    fn device_id(&self) -> &str {
        "legacy-cover-logo"
    }

    fn kind(&self) -> LightingSinkKind {
        LightingSinkKind::CoverLogo
    }

    fn led_count(&self) -> usize {
        1
    }

    fn max_target_fps(&self) -> u32 {
        HID_BAR_LOGO_MAX_FPS
    }

    fn supports_hardware_effects(&self) -> bool {
        true
    }

    fn apply_frame(&mut self, frame_cells: &[LightingRgb], brightness_percent: u8) -> bool {
        FrameProjection::project_to_leds(
            frame_cells,
            LightingSinkKind::CoverLogo,
            &mut self.single_scratch,
        );
        let bri = brightness_percent.min(100);
        self.client
            .set_logo_lighting(if bri == 0 { 0 } else { 1 }, self.single_scratch[0], bri, 1)
    }

    fn apply_static(&mut self, led_colors: &[LightingRgb], brightness_percent: u8) -> bool {
        if led_colors.is_empty() {
            return false;
        }
        let bri = brightness_percent.min(100);
        self.client
            .set_logo_lighting(if bri == 0 { 0 } else { 1 }, led_colors[0], bri, 1)
    }

    fn apply_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        _direction: i32,
        _random_colors: bool,
    ) -> bool {
        let bri = brightness_percent.min(100);
        let logo_mode = mode_id.clamp(0, 3);
        let speed = ((speed_percent.max(1) as f64) / 20.0)
            .round()
            .clamp(1.0, 5.0) as u8;
        self.client
            .set_logo_lighting(if bri == 0 { 0 } else { logo_mode }, color, bri, speed)
    }

    fn apply_built_in_hardware_effect(
        &mut self,
        mode_id: i32,
        color: LightingRgb,
        speed_percent: u8,
        brightness_percent: u8,
        direction: i32,
        random_colors: bool,
    ) -> bool {
        let Some(bi) = built_in_from_i32(mode_id) else {
            return false;
        };
        let mapped = LightingSinkHelpers::map_built_in_to_cover_logo_mode(bi) as i32;
        self.apply_hardware_effect(
            mapped,
            color,
            speed_percent,
            brightness_percent,
            direction,
            random_colors,
        )
    }
}

// ── 7. AcerEcHidBacklight ─────────────────────────────────────────────────────

/// Status returned by `AcerEcHidBacklight::try_get`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EcBacklightStatus {
    pub enabled: bool,
    pub brightness: u16,
    pub timeout_seconds: u16,
}

struct BacklightInner {
    transport: Option<Box<dyn HidReportTransport>>,
    feature_len: usize,
    next_probe_ms: u64,
}

/// Keyboard backlight auto-off channel over Acer EC HID feature report `0xA0`
/// on `1025174B` (usage page `0xFF05`, 64-byte payload).
pub struct AcerEcHidBacklight {
    opener: Arc<dyn HidTransportOpener>,
    timing: Arc<dyn DeviceTiming>,
    inner: DeviceState<BacklightInner>,
}

impl fmt::Debug for AcerEcHidBacklight {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcerEcHidBacklight").finish_non_exhaustive()
    }
}

impl AcerEcHidBacklight {
    pub const REPORT_ID: u8 = 0xA0;
    pub const PAYLOAD_LENGTH: usize = 64;
    pub const EC_HARDWARE_ID: &'static str = "1025174B";
    pub const COMMAND_USAGE_PAGE: u16 = 0xFF05;
    pub const COMMAND: u16 = 0x000A;
    pub const OPERATION_SET: u8 = 0x01;
    pub const OPERATION_GET: u8 = 0x02;
    pub const KEYBOARD_BACKLIGHT_DEVICE: u8 = 0x02;
    pub const SUCCESS_CODE: u16 = 0xE000;
    const RETRY_BACKOFF_MS: u64 = 5000;

    pub fn new(opener: Arc<dyn HidTransportOpener>, timing: Option<Arc<dyn DeviceTiming>>) -> Self {
        Self {
            opener,
            timing: timing.unwrap_or_else(default_timing),
            inner: DeviceState::new(BacklightInner {
                transport: None,
                feature_len: 0,
                next_probe_ms: 0,
            }),
        }
    }

    pub fn build_set_payload(brightness: i32, timeout_seconds: i32) -> [u8; Self::PAYLOAD_LENGTH] {
        let mut payload = Self::build_header(Self::OPERATION_SET);
        payload[6..8].copy_from_slice(&1u16.to_le_bytes());
        let bri = brightness.clamp(0, 100) as u16;
        let secs = timeout_seconds.clamp(0, u16::MAX as i32) as u16;
        payload[8..10].copy_from_slice(&bri.to_le_bytes());
        payload[10..12].copy_from_slice(&secs.to_le_bytes());
        payload
    }

    pub fn build_get_payload() -> [u8; Self::PAYLOAD_LENGTH] {
        Self::build_header(Self::OPERATION_GET)
    }

    fn build_header(operation: u8) -> [u8; Self::PAYLOAD_LENGTH] {
        let mut payload = [0u8; Self::PAYLOAD_LENGTH];
        payload[1] = Self::REPORT_ID;
        payload[2..4].copy_from_slice(&Self::COMMAND.to_le_bytes());
        payload[4] = operation;
        payload[5] = Self::KEYBOARD_BACKLIGHT_DEVICE;
        payload
    }

    pub fn is_acknowledged(reply: &[u8]) -> bool {
        reply.len() >= 4
            && u16::from_le_bytes([reply[0], reply[1]]) == Self::SUCCESS_CODE
            && u16::from_le_bytes([reply[2], reply[3]]) == Self::COMMAND
    }

    pub fn try_parse_status(reply: &[u8]) -> Option<EcBacklightStatus> {
        if reply.len() < 12
            || !Self::is_acknowledged(reply)
            || reply[5] != Self::KEYBOARD_BACKLIGHT_DEVICE
        {
            return None;
        }
        Some(EcBacklightStatus {
            enabled: u16::from_le_bytes([reply[6], reply[7]]) != 0,
            brightness: u16::from_le_bytes([reply[8], reply[9]]),
            timeout_seconds: u16::from_le_bytes([reply[10], reply[11]]),
        })
    }

    pub fn is_available(&self) -> bool {
        let Ok(mut inner) = self.inner.acquire() else {
            return false;
        };
        self.ensure_open_locked(&mut inner)
    }

    /// Sets brightness (`0..=100`) and auto-off timeout in seconds (`0` keeps backlight on).
    pub fn try_set(&self, brightness: i32, timeout_seconds: i32) -> bool {
        let payload = Self::build_set_payload(brightness, timeout_seconds);
        let Ok(mut inner) = self.inner.acquire() else {
            return false;
        };
        let Some(reply) = self.transact_locked(&mut inner, &payload) else {
            return false;
        };
        Self::is_acknowledged(&reply)
    }

    pub fn try_get(&self) -> Option<EcBacklightStatus> {
        let payload = Self::build_get_payload();
        let mut inner = self.inner.acquire().ok()?;
        let reply = self.transact_locked(&mut inner, &payload)?;
        Self::try_parse_status(&reply)
    }

    fn transact_locked(
        &self,
        inner: &mut BacklightInner,
        payload: &[u8; Self::PAYLOAD_LENGTH],
    ) -> Option<Vec<u8>> {
        if !self.ensure_open_locked(inner) {
            return None;
        }
        let feature_len = inner.feature_len;
        let mut report = vec![0u8; feature_len];
        report[0] = Self::REPORT_ID;
        let copy_len = payload.len().min(feature_len.saturating_sub(1));
        report[1..1 + copy_len].copy_from_slice(&payload[..copy_len]);
        let set_res = inner.transport.as_mut()?.set_feature(&report);
        if set_res.is_err() {
            self.fail_locked(inner);
            return None;
        }
        // AcerHardwareService waits 20 ms before reading the reply.
        self.timing.sleep(Duration::from_millis(20));
        report.fill(0);
        report[0] = Self::REPORT_ID;
        let get_res = inner.transport.as_mut()?.get_feature(&mut report);
        if get_res.is_err() {
            self.fail_locked(inner);
            return None;
        }
        Some(report[1..].to_vec())
    }

    fn fail_locked(&self, inner: &mut BacklightInner) {
        if let Some(mut t) = inner.transport.take() {
            t.close();
        }
        inner.feature_len = 0;
        inner.next_probe_ms = self.timing.now_ms().saturating_add(Self::RETRY_BACKOFF_MS);
    }

    fn ensure_open_locked(&self, inner: &mut BacklightInner) -> bool {
        if has_open_handle(&inner.transport) {
            return true;
        }
        let now = self.timing.now_ms();
        if now < inner.next_probe_ms {
            return false;
        }
        inner.next_probe_ms = now.saturating_add(Self::RETRY_BACKOFF_MS);
        let Ok(paths) = self.opener.enumerate_paths() else {
            return false;
        };
        for path in paths {
            if !contains_ci(&path, Self::EC_HARDWARE_ID) || is_windows_exclusive_hid_path(&path) {
                continue;
            }
            let Ok(Some(meta)) = self.opener.inspect_collection(&path) else {
                continue;
            };
            if meta.usage_page != Self::COMMAND_USAGE_PAGE
                || meta.feature_report_len < Self::PAYLOAD_LENGTH + 1
            {
                continue;
            }
            if let Ok(transport) = self.opener.open_collection(&path, true) {
                inner.transport = Some(transport);
                inner.feature_len = meta.feature_report_len;
                return true;
            }
        }
        false
    }

    pub fn dispose(&self) {
        let Some(mut inner) = self.inner.close() else {
            return;
        };
        if let Some(mut t) = inner.transport.take() {
            t.close();
        }
    }
}

impl Drop for AcerEcHidBacklight {
    fn drop(&mut self) {
        self.dispose();
    }
}

// ── 8. OemLightingController ──────────────────────────────────────────────────

/// Discovery lifecycle state matching `CapabilitySupportState` in `OemLightingController.cs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightingDiscoveryState {
    Unknown,
    Detecting,
    Supported,
    Unsupported,
}

/// Pluggable discovery backends supplied to [`OemLightingController`].
#[derive(Default)]
pub struct LightingControllerBackends {
    pub hid_opener: Option<Arc<dyn HidTransportOpener>>,
    pub ec_source: Option<Arc<dyn EcDiscoverySource>>,
    pub pipe_transport: Option<Arc<dyn PipeTransport>>,
    pub timing: Option<Arc<dyn DeviceTiming>>,
}

impl fmt::Debug for LightingControllerBackends {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LightingControllerBackends")
            .field("has_hid_opener", &self.hid_opener.is_some())
            .field("has_ec_source", &self.ec_source.is_some())
            .field("has_pipe_transport", &self.pipe_transport.is_some())
            .finish()
    }
}

type DeviceApplyFn =
    Box<dyn Fn(&DeviceLightingConfig) -> Result<(), LightingDeviceError> + Send + Sync>;
type DeviceReadBrightnessFn = Box<dyn Fn() -> Option<u8> + Send + Sync>;
type DeviceApplyOffFn = Box<dyn Fn() -> Result<(), LightingDeviceError> + Send + Sync>;

struct ControllerDevice {
    info: LightingDeviceInfo,
    apply: DeviceApplyFn,
    read_brightness: Option<DeviceReadBrightnessFn>,
    apply_off: Option<DeviceApplyOffFn>,
}

#[derive(Default)]
struct ControllerState {
    devices: BTreeMap<String, Arc<ControllerDevice>>,
    usb_devices: Vec<Arc<OemUsbLightingDevice>>,
    darfon_logos: Vec<Arc<DarfonCoverLogoDevice>>,
    darfon_lightbars: Vec<Arc<DarfonLightbarDevice>>,
    hid_devices: Vec<Arc<AcerHidLightingDevice>>,
    ec_devices: Vec<Arc<AcerEcLightingDevice>>,
    pipe_devices: Vec<(Arc<AcerLightingPipeClient>, AcerPipeDeviceInfo, usize)>,
    discovered: bool,
    discovering: bool,
    disposed: bool,
    snapshot: Option<Vec<LightingDeviceInfo>>,
    last_diagnostics: Vec<String>,
}

/// Coordinates multi-transport OEM lighting discovery, validation, apply,
/// brightness readback, fallback writes, resume recovery, and sink creation
/// without opening duplicate hardware handles.
pub struct OemLightingController {
    backends: LightingControllerBackends,
    product_name: Mutex<Option<String>>,
    dynamic_lighting_probe: Arc<dyn DynamicLightingProbe>,
    state: Mutex<ControllerState>,
}

impl fmt::Debug for OemLightingController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OemLightingController")
            .field("discovery_state", &self.discovery_state())
            .finish_non_exhaustive()
    }
}

impl OemLightingController {
    pub fn new(backends: LightingControllerBackends) -> Self {
        Self {
            backends,
            product_name: Mutex::new(None),
            dynamic_lighting_probe: Arc::new(WindowsDynamicLightingProbe),
            state: Mutex::new(ControllerState::default()),
        }
    }

    /// Associates a system product name (e.g. from SMBIOS) used for RGB blocklist and
    /// Windows 11 Dynamic Lighting ownership checks.
    pub fn with_product_name(self, product_name: impl Into<String>) -> Self {
        *self.product_name.lock().unwrap_or_else(|e| e.into_inner()) = Some(product_name.into());
        self
    }

    /// Injects a custom [`DynamicLightingProbe`] (used in unit tests to simulate
    /// `HKCU\Software\Microsoft\Lighting\AmbientLightingEnabled`).
    pub fn with_dynamic_lighting_probe(mut self, probe: Arc<dyn DynamicLightingProbe>) -> Self {
        self.dynamic_lighting_probe = probe;
        self
    }

    /// Returns `true` when this system is a Windows 11 Dynamic Lighting model
    /// (`PH16-73`, `PH18-73`, `PH18-I71`, `PH18-I72`, `PT14-52T`) and Windows Dynamic Lighting
    /// (`AmbientLightingEnabled`) currently owns RGB output.
    pub fn is_windows_dynamic_lighting_active(&self) -> bool {
        let product = self
            .product_name
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        is_dynamic_lighting_owning_device(
            product.as_deref(),
            Some(self.dynamic_lighting_probe.as_ref()),
        )
    }

    fn ensure_not_owned_by_dynamic_lighting(&self) -> Result<(), LightingDeviceError> {
        if self.is_windows_dynamic_lighting_active() {
            return Err(LightingDeviceError::Busy(
                "Windows 11 Dynamic Lighting is enabled and currently owns lighting on this model."
                    .into(),
            ));
        }
        Ok(())
    }

    pub fn discovery_state(&self) -> LightingDiscoveryState {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.discovering {
            LightingDiscoveryState::Detecting
        } else if !st.discovered {
            LightingDiscoveryState::Unknown
        } else if !st.devices.is_empty() {
            LightingDiscoveryState::Supported
        } else {
            LightingDiscoveryState::Unsupported
        }
    }

    pub fn cached_devices(&self) -> Vec<LightingDeviceInfo> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot
            .clone()
            .unwrap_or_default()
    }

    pub fn diagnostics(&self) -> Vec<String> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last_diagnostics
            .clone()
    }

    pub fn has_cached_keyboard(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot
            .as_ref()
            .is_some_and(|list| list.iter().any(|d| d.kind == "Keyboard"))
    }

    pub fn has_keyboard(&self) -> Result<bool, LightingDeviceError> {
        Ok(self.discover(false)?.iter().any(|d| d.kind == "Keyboard"))
    }

    /// Runs hardware discovery (`refresh = true` forces a re-scan after initial discovery;
    /// `refresh = false` returns the cached snapshot so animation/sync paths never re-scan).
    /// Never writes lighting state.
    pub fn discover(&self, refresh: bool) -> Result<Vec<LightingDeviceInfo>, LightingDeviceError> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.disposed {
            return Err(LightingDeviceError::Closed("OemLightingController"));
        }
        if st.discovering {
            return Err(LightingDeviceError::Busy(
                "Lighting discovery in progress.".into(),
            ));
        }
        if !st.discovered || refresh {
            st.discovering = true;
            drop(st);
            // Publish one complete snapshot. Enumeration, WMI and service
            // queries must never run while holding the controller lock.
            let mut discovered = ControllerState::default();
            self.discover_core(&mut discovered);
            discovered.snapshot = Some(LightingDeviceInfo::unique_targets(
                discovered
                    .devices
                    .values()
                    .map(|d| d.info.clone())
                    .collect(),
            ));
            st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.disposed {
                drop(st);
                return Err(LightingDeviceError::Closed("OemLightingController"));
            }
            *st = discovered;
        }
        Ok(st.snapshot.clone().unwrap_or_default())
    }

    fn discover_core(&self, st: &mut ControllerState) {
        st.discovered = true;
        st.last_diagnostics.clear();
        let timing = self.backends.timing.clone().unwrap_or_else(default_timing);

        let initial_product = self
            .product_name
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if AcerEcLightingProtocol::is_rgb_blocklisted_model(initial_product.as_deref()) {
            st.last_diagnostics.push(format!(
                "{} is blocklisted from RGB lighting discovery.",
                initial_product.as_deref().unwrap_or("Model")
            ));
            return;
        }

        let mut hid_paths = Vec::new();
        if let Some(opener) = &self.backends.hid_opener {
            match opener.enumerate_paths() {
                Ok(raw) => hid_paths = dedup_paths_ci(&raw),
                Err(e) => st.last_diagnostics.push(format!("HID enumeration: {e}")),
            }
        }

        // 1. OEM per-key USB keyboards (Acer / Darfon / Sunrex).
        if let Some(opener) = &self.backends.hid_opener {
            for usb in OemUsbLightingDevice::discover_with_opener(
                Arc::clone(opener),
                &hid_paths,
                Some(Arc::clone(&timing)),
            ) {
                let usb = Arc::new(usb);
                let leds: Vec<LightingLedInfo> = usb
                    .keys
                    .iter()
                    .map(|k| LightingLedInfo {
                        index: k.index,
                        name: k.name.clone(),
                    })
                    .collect();
                if leds.is_empty() {
                    continue;
                }
                let max_index = leds.iter().map(|l| l.index).max().unwrap_or(0).max(0) as usize;
                let mut modes = vec![
                    LightingModeInfo {
                        value: ModeKeyLighting::FOLLOW_OPERATING_MODE,
                        name: "Mode".into(),
                        supports_speed: false,
                        supports_color: true,
                        supports_random_colors: false,
                        speed_min: 1,
                        speed_max: 9,
                        direction_flags: 0,
                        default_direction: 0,
                    },
                    LightingModeInfo {
                        value: -1,
                        name: "Static / individual keys".into(),
                        supports_speed: false,
                        supports_color: true,
                        supports_random_colors: false,
                        speed_min: 1,
                        speed_max: 9,
                        direction_flags: 0,
                        default_direction: 0,
                    },
                ];
                for m in usb.editor_modes() {
                    let supports_speed = m.supports_speed();
                    let supports_color = m.supports_color();
                    let supports_random_colors = m.supports_random_colors();
                    modes.push(LightingModeInfo {
                        value: m.id as i32,
                        name: m.name,
                        supports_speed,
                        supports_color,
                        supports_random_colors,
                        speed_min: m.speed_min,
                        speed_max: m.speed_max,
                        direction_flags: m.flags & 0x0E,
                        default_direction: m.default_direction,
                    });
                }
                let info = LightingDeviceInfo {
                    id: format!("usb:{}", stable_id_hex16(&usb.id)),
                    name: usb.name.clone(),
                    kind: "Keyboard".into(),
                    details: format!(
                        "{} individually addressable keys • hardware lighting effects",
                        leds.len()
                    ),
                    leds: leds.clone(),
                    modes: modes.clone(),
                };
                let usb_apply = Arc::clone(&usb);
                let usb_bri = Arc::clone(&usb);
                let usb_off = Arc::clone(&usb);
                let leds_off_len = max_index + 1;
                let leds_apply = leds;
                let modes_apply = modes;
                st.usb_devices.push(usb);
                st.devices.insert(
                    info.id.clone(),
                    Arc::new(ControllerDevice {
                        info,
                        apply: Box::new(move |settings| {
                            if settings.mode != -1
                                && settings.mode != ModeKeyLighting::FOLLOW_OPERATING_MODE
                            {
                                let logical = OemUsbLightingProtocol::normalize_logical_mode_id(
                                    usb_apply.family,
                                    usb_apply.product_id,
                                    settings.mode as u8,
                                );
                                let editor_modes = usb_apply.editor_modes();
                                let mode = editor_modes
                                    .iter()
                                    .find(|m| m.id == logical)
                                    .ok_or_else(|| {
                                        LightingDeviceError::Unsupported(
                                            "The selected hardware effect is unavailable.".into(),
                                        )
                                    })?;
                                let speed = resolve_animation_speed(
                                    settings,
                                    mode.speed_min,
                                    mode.speed_max,
                                )? as u8;
                                let dir = modes_apply
                                    .iter()
                                    .find(|m| m.value == mode.id as i32)
                                    .map_or(mode.default_direction, |mi| {
                                        resolve_mode_direction(mi, settings.direction)
                                    }) as u8;
                                let rgb = parse_color_hex(&settings.color_hex)?;
                                return usb_apply.try_apply_mode(
                                    mode.id,
                                    rgb,
                                    settings.brightness as u8,
                                    Some(speed),
                                    dir,
                                    settings.random_colors,
                                );
                            }
                            let mut colors = vec![LightingRgb::BLACK; max_index + 1];
                            for led in &leds_apply {
                                if led.index >= 0 {
                                    colors[led.index as usize] =
                                        color_for_led(settings, led.index)?;
                                }
                            }
                            usb_apply.apply_colors(&colors, settings.brightness as u8)
                        }),
                        read_brightness: Some(Box::new(move || usb_bri.try_read_brightness())),
                        apply_off: Some(Box::new(move || {
                            let off = vec![LightingRgb::BLACK; leds_off_len];
                            usb_off.apply_colors(&off, 0)
                        })),
                    }),
                );
            }

            // 2. Darfon USB Cover Logo (0D62:BA51, A00A, A01A, A54A, A56A).
            for logo in DarfonCoverLogoDevice::discover_with_timing(
                opener.as_ref(),
                &hid_paths,
                timing.clone(),
            ) {
                let logo = Arc::new(logo);
                let leds = (0..logo.led_count())
                    .map(|i| LightingLedInfo {
                        index: i as i32,
                        name: format!("LED {}", i + 1),
                    })
                    .collect();
                let modes = build_darfon_cover_logo_modes();
                let info = LightingDeviceInfo {
                    id: format!("usb:{}", stable_id_hex16(&logo.id)),
                    name: logo.name.to_string(),
                    kind: "Logo".into(),
                    leds,
                    modes: modes.clone(),
                    details: "Darfon USB cover logo • 3 segments and hardware effects".into(),
                };
                let logo_apply = Arc::clone(&logo);
                let logo_off = Arc::clone(&logo);
                st.darfon_logos.push(logo);
                st.devices.insert(
                    info.id.clone(),
                    Arc::new(ControllerDevice {
                        info,
                        apply: Box::new(move |settings| {
                            if settings.mode == ModeKeyLighting::FOLLOW_OPERATING_MODE
                                || settings.mode == DarfonCoverLogoProtocol::MODE_STATIC as i32
                            {
                                let c = parse_color_hex(&settings.color_hex)?;
                                logo_apply.apply_uniform_color(
                                    c.r,
                                    c.g,
                                    c.b,
                                    settings.brightness as u8,
                                    true,
                                )
                            } else {
                                let dir = modes
                                    .iter()
                                    .find(|m| m.value == settings.mode)
                                    .map_or(0, |mi| resolve_mode_direction(mi, settings.direction))
                                    as u8;
                                logo_apply.apply_mode_with_params(
                                    settings.mode as u8,
                                    settings.brightness as u8,
                                    3,
                                    dir,
                                    false,
                                    0,
                                    0,
                                    0,
                                )
                            }
                        }),
                        read_brightness: None,
                        apply_off: Some(Box::new(move || logo_off.apply_off())),
                    }),
                );
            }

            // 2b. Darfon USB MilkyWay Lightbar (0D62:A00A/A01A/A54A/A56A) & InfiniteRing (0D62:A20A/A21A/A55A).
            for bar in DarfonLightbarDevice::discover_with_timing(
                opener.as_ref(),
                &hid_paths,
                timing.clone(),
            ) {
                let bar = Arc::new(bar);
                let leds = (0..bar.led_count())
                    .map(|i| LightingLedInfo {
                        index: i as i32,
                        name: format!("LED {}", i + 1),
                    })
                    .collect();
                let modes = build_darfon_lightbar_modes();
                let details = match bar.kind {
                    DarfonLightbarKind::MilkyWay => {
                        "Darfon USB MilkyWay lightbar • 2 LEDs and hardware effects".into()
                    }
                    DarfonLightbarKind::InfiniteRing => {
                        "Darfon USB InfiniteRing • 2 LEDs and hardware effects".into()
                    }
                };
                let info = LightingDeviceInfo {
                    id: bar.id.clone(),
                    name: bar.name.to_string(),
                    kind: "Light bar".into(),
                    leds,
                    modes: modes.clone(),
                    details,
                };
                let bar_apply = Arc::clone(&bar);
                let bar_off = Arc::clone(&bar);
                st.darfon_lightbars.push(bar);
                st.devices.insert(
                    info.id.clone(),
                    Arc::new(ControllerDevice {
                        info,
                        apply: Box::new(move |settings| {
                            let c = parse_color_hex(&settings.color_hex)?;
                            if settings.mode == ModeKeyLighting::FOLLOW_OPERATING_MODE
                                || settings.mode == DarfonLightbarProtocol::MODE_STATIC as i32
                            {
                                bar_apply.apply_uniform_color(
                                    c.r,
                                    c.g,
                                    c.b,
                                    settings.brightness as u8,
                                )
                            } else {
                                let mi = modes
                                    .iter()
                                    .find(|m| m.value == settings.mode)
                                    .ok_or_else(|| {
                                        LightingDeviceError::Unsupported(
                                            "Unsupported Darfon lightbar mode.".into(),
                                        )
                                    })?;
                                let speed =
                                    resolve_animation_speed(settings, mi.speed_min, mi.speed_max)?
                                        as u8;
                                let dir = resolve_mode_direction(mi, settings.direction) as u8;
                                bar_apply.apply_mode(
                                    settings.mode as u8,
                                    settings.brightness as u8,
                                    speed,
                                    dir,
                                    settings.random_colors,
                                    c.r,
                                    c.g,
                                    c.b,
                                )
                            }
                        }),
                        read_brightness: None,
                        apply_off: Some(Box::new(move || bar_off.apply_off())),
                    }),
                );
            }
        }

        // 3. Acer KYD100 HID targets.
        let mut has_hid_targets = false;
        if let Some(opener) = &self.backends.hid_opener {
            let (hid_devices, diag) = AcerHidLightingDevice::discover_with_shared_opener(
                Arc::clone(opener),
                &hid_paths,
                Some(Arc::clone(&timing)),
            );
            if !diag.is_empty() {
                st.last_diagnostics.push(diag);
            }
            has_hid_targets = !hid_devices.is_empty();
            for hid in hid_devices {
                let hid = Arc::new(hid);
                let leds: Vec<LightingLedInfo> = (0..hid.led_count)
                    .map(|i| LightingLedInfo {
                        index: i as i32,
                        name: if hid.kind == "Keyboard" {
                            format!("Zone {}", i + 1)
                        } else {
                            format!("LED {}", i + 1)
                        },
                    })
                    .collect();
                let mut modes = vec![LightingModeInfo {
                    value: ModeKeyLighting::FOLLOW_OPERATING_MODE,
                    name: "Mode".into(),
                    supports_speed: false,
                    supports_color: false,
                    supports_random_colors: false,
                    speed_min: 1,
                    speed_max: 9,
                    direction_flags: 0,
                    default_direction: 0,
                }];
                if hid.led_count > 1 {
                    modes.push(LightingModeInfo {
                        value: -1,
                        name: "Custom colors".into(),
                        supports_speed: false,
                        supports_color: true,
                        supports_random_colors: false,
                        speed_min: 1,
                        speed_max: 9,
                        direction_flags: 0,
                        default_direction: 0,
                    });
                }
                for m in &hid.modes {
                    modes.push(LightingModeInfo {
                        value: m.value as i32,
                        name: m.name.to_string(),
                        supports_speed: AcerHidLightingProtocol::supports_animation_speed(
                            hid.target,
                            hid.led_count,
                            hid.maximum_speed,
                            m.value,
                        ),
                        // Static (2), Breathing (4), Shifting (8), and Meteor (10) accept RGB;
                        // Neon (5), Wave (7), Zoom (9), and Twinkling (11) are multi-color/rainbow.
                        supports_color: matches!(m.value, 2 | 4 | 8 | 10),
                        supports_random_colors: false,
                        speed_min: 1,
                        speed_max: hid.maximum_speed as i32,
                        direction_flags: AcerHidLightingProtocol::direction_flags(
                            m.value,
                            hid.has_direction_field(),
                        ),
                        default_direction: 0,
                    });
                }
                let info = LightingDeviceInfo {
                    id: hid.id.clone(),
                    name: hid.name.clone(),
                    kind: hid.kind.clone(),
                    details: format!(
                        "{} independently controlled {} • detected hardware effects",
                        hid.led_count,
                        if hid.kind == "Keyboard" {
                            "zones"
                        } else {
                            "LEDs"
                        }
                    ),
                    leds: leds.clone(),
                    modes: modes.clone(),
                };
                let hid_apply = Arc::clone(&hid);
                let hid_off = Arc::clone(&hid);
                let leds_len = leds.len();
                let modes_apply = modes;
                st.hid_devices.push(hid);
                st.devices.insert(
                    info.id.clone(),
                    Arc::new(ControllerDevice {
                        info,
                        apply: Box::new(move |settings| {
                            if settings.mode == -1 {
                                let mut packed = Vec::with_capacity(leds.len());
                                for led in &leds {
                                    packed.push(LightingSinkHelpers::pack_bbggrr(color_for_led(
                                        settings, led.index,
                                    )?));
                                }
                                hid_apply.apply_colors(&packed, settings.brightness as u8)
                            } else if settings.mode == ModeKeyLighting::FOLLOW_OPERATING_MODE {
                                if hid_apply.kind == "Keyboard" && leds_len == 4 {
                                    let mut packed = Vec::with_capacity(leds.len());
                                    for led in &leds {
                                        packed.push(LightingSinkHelpers::pack_bbggrr(
                                            color_for_led(settings, led.index)?,
                                        ));
                                    }
                                    hid_apply.apply_colors(&packed, settings.brightness as u8)
                                } else {
                                    let c = parse_color_hex(&settings.color_hex)?;
                                    hid_apply.apply_mode(
                                        2,
                                        0,
                                        settings.brightness as u8,
                                        0,
                                        c.r,
                                        c.g,
                                        c.b,
                                    )
                                }
                            } else {
                                let c = parse_color_hex(&settings.color_hex)?;
                                let speed = if hid_apply.maximum_speed == 0 {
                                    0
                                } else {
                                    resolve_animation_speed(
                                        settings,
                                        1,
                                        hid_apply.maximum_speed as i32,
                                    )? as u8
                                };
                                let dir = modes_apply
                                    .iter()
                                    .find(|m| m.value == settings.mode)
                                    .filter(|m| m.direction_flags != 0)
                                    .map(|m| {
                                        AcerHidLightingProtocol::native_direction(
                                            resolve_mode_direction(m, settings.direction),
                                        )
                                        .unwrap_or(0)
                                    })
                                    .unwrap_or(0);
                                hid_apply.apply_mode(
                                    settings.mode as u8,
                                    speed,
                                    settings.brightness as u8,
                                    dir,
                                    c.r,
                                    c.g,
                                    c.b,
                                )
                            }
                        }),
                        read_brightness: None,
                        apply_off: Some(Box::new(move || hid_off.apply_mode(2, 0, 0, 0, 0, 0, 0))),
                    }),
                );
            }
        }

        // 4. Direct WMI EC lighting.
        if let Some(ec_source) = &self.backends.ec_source {
            let has_cover_logo = st.devices.values().any(|d| d.info.is_cover_logo());
            let (ec_devices, diag, probed_product) =
                AcerEcLightingDevice::discover_with_source_and_product(
                    ec_source.as_ref(),
                    has_hid_targets,
                    has_cover_logo,
                    Some(Arc::clone(&timing)),
                );
            if let Some(probed) = probed_product {
                let mut guard = self.product_name.lock().unwrap_or_else(|e| e.into_inner());
                if guard.is_none() {
                    *guard = Some(probed);
                }
            }
            if !diag.is_empty() {
                st.last_diagnostics.push(diag);
            }
            for ec in ec_devices {
                let ec = Arc::new(ec);
                st.ec_devices.push(Arc::clone(&ec));
                // Keep EC keyboard available for fallback writes without adding a duplicate UI entry.
                if ec.is_keyboard() && st.devices.values().any(|d| d.info.kind == "Keyboard") {
                    continue;
                }
                let leds: Vec<LightingLedInfo> = (0..ec.led_count)
                    .map(|i| LightingLedInfo {
                        index: i as i32,
                        name: if ec.is_keyboard() {
                            format!("Zone {}", i + 1)
                        } else {
                            format!("LED {}", i + 1)
                        },
                    })
                    .collect();
                let modes = if ec.is_logo() {
                    build_ec_logo_modes()
                } else {
                    build_ec_modes(ec.is_keyboard(), ec.led_count)
                };
                let kind = if ec.is_keyboard() {
                    "Keyboard"
                } else if ec.is_logo() {
                    "Logo"
                } else {
                    "Light bar"
                };
                let details = if ec.is_keyboard() {
                    format!("Keyboard with {} independent color zones", ec.led_count)
                } else if ec.is_base_logo() {
                    "Predator base logo below keyboard • hardware effects".into()
                } else if ec.is_logo() {
                    "Predator cover logo • hardware effects".into()
                } else {
                    "Colors apply to this bar. Hardware animations affect all light bars.".into()
                };
                let info = LightingDeviceInfo {
                    id: ec.id.clone(),
                    name: ec.name.clone(),
                    kind: kind.into(),
                    leds: leds.clone(),
                    modes: modes.clone(),
                    details,
                };
                let ec_apply = Arc::clone(&ec);
                let ec_bri = Arc::clone(&ec);
                let ec_off = Arc::clone(&ec);
                let modes_apply = modes;
                st.devices.insert(
                    info.id.clone(),
                    Arc::new(ControllerDevice {
                        info,
                        apply: Box::new(move |settings| {
                            if ec_apply.is_logo() {
                                let c = parse_color_hex(&settings.color_hex)?;
                                if settings.mode == ModeKeyLighting::FOLLOW_OPERATING_MODE
                                    || settings.mode == 1
                                {
                                    return ec_apply.apply_colors(
                                        &[LightingSinkHelpers::pack_bbggrr(c)],
                                        settings.brightness as u8,
                                    );
                                }
                                let mi = modes_apply
                                    .iter()
                                    .find(|m| m.value == settings.mode)
                                    .ok_or_else(|| {
                                        LightingDeviceError::Unsupported(
                                            "Unsupported EC logo mode.".into(),
                                        )
                                    })?;
                                let speed =
                                    resolve_animation_speed(settings, mi.speed_min, mi.speed_max)?
                                        as u8;
                                return ec_apply.apply_mode(
                                    settings.mode as u8,
                                    speed,
                                    settings.brightness as u8,
                                    0,
                                    c.r,
                                    c.g,
                                    c.b,
                                );
                            }
                            if settings.mode == -1
                                || settings.mode == ModeKeyLighting::FOLLOW_OPERATING_MODE
                            {
                                let mut packed = Vec::with_capacity(leds.len());
                                for led in &leds {
                                    packed.push(LightingSinkHelpers::pack_bbggrr(color_for_led(
                                        settings, led.index,
                                    )?));
                                }
                                return ec_apply.apply_colors(&packed, settings.brightness as u8);
                            }
                            let c = parse_color_hex(&settings.color_hex)?;
                            let mi = modes_apply
                                .iter()
                                .find(|m| m.value == settings.mode)
                                .ok_or_else(|| {
                                    LightingDeviceError::Unsupported(
                                        "Unsupported EC lighting mode.".into(),
                                    )
                                })?;
                            let speed =
                                resolve_animation_speed(settings, mi.speed_min, mi.speed_max)?
                                    as u8;
                            let dir = if mi.direction_flags != 0 {
                                AcerHidLightingProtocol::native_direction(resolve_mode_direction(
                                    mi,
                                    settings.direction,
                                ))
                                .unwrap_or(1)
                            } else {
                                1
                            };
                            ec_apply.apply_mode(
                                settings.mode as u8,
                                speed,
                                settings.brightness as u8,
                                dir,
                                c.r,
                                c.g,
                                c.b,
                            )
                        }),
                        read_brightness: if ec.is_logo() {
                            None
                        } else {
                            Some(Box::new(move || ec_bri.try_read_brightness()))
                        },
                        apply_off: Some(Box::new(move || {
                            let zeros = vec![0u32; ec_off.led_count];
                            ec_off.apply_colors(&zeros, 0)
                        })),
                    }),
                );
            }
        }

        // 5. Optional already-running AcerLightingService named pipe (never starts it).
        if let Some(pipe_transport) = &self.backends.pipe_transport
            && pipe_transport.is_service_running(ACER_LIGHTING_SERVICE_NAME)
        {
            match AcerLightingPipeClient::new(
                Arc::clone(pipe_transport),
                Some(Duration::from_secs(5)),
            ) {
                Ok(client) => {
                    let client = Arc::new(client);
                    match client.get_device_count() {
                        Ok(count) if count <= AcerLightingPipeClient::MAX_DEVICES => {
                            for idx in 0..count {
                                let (Ok(device), Ok(colors)) =
                                    (client.get_device_info(idx), client.get_device_leds(idx))
                                else {
                                    continue;
                                };
                                if colors.is_empty() || colors.len() > 1024 {
                                    continue;
                                }
                                let leds: Vec<LightingLedInfo> = (0..colors.len())
                                    .map(|i| LightingLedInfo {
                                        index: i as i32,
                                        name: format!("LED {}", i + 1),
                                    })
                                    .collect();
                                let mut modes: Vec<LightingModeInfo> = device
                                    .modes
                                    .iter()
                                    .map(|m| LightingModeInfo {
                                        value: m.value,
                                        name: m.name.clone(),
                                        supports_speed: (m.flags & 1) != 0,
                                        supports_color: (m.flags & 0x40) != 0,
                                        supports_random_colors: (m.flags & 0x80) != 0,
                                        speed_min: m.speed_min,
                                        speed_max: m.speed_max,
                                        direction_flags: m.flags & 0x0E,
                                        default_direction: m.direction,
                                    })
                                    .collect();
                                let direct_value = device
                                    .modes
                                    .iter()
                                    .find(|m| contains_ci(&m.name, "direct"))
                                    .map(|m| m.value);
                                if direct_value.is_some() && colors.len() > 1 {
                                    modes.insert(
                                        0,
                                        LightingModeInfo {
                                            value: -1,
                                            name: "Custom colors".into(),
                                            supports_speed: false,
                                            supports_color: true,
                                            supports_random_colors: false,
                                            speed_min: 1,
                                            speed_max: 9,
                                            direction_flags: 0,
                                            default_direction: 0,
                                        },
                                    );
                                }
                                if modes.is_empty() {
                                    continue;
                                }
                                modes.insert(
                                    0,
                                    LightingModeInfo {
                                        value: ModeKeyLighting::FOLLOW_OPERATING_MODE,
                                        name: "Mode".into(),
                                        supports_speed: false,
                                        supports_color: true,
                                        supports_random_colors: false,
                                        speed_min: 1,
                                        speed_max: 9,
                                        direction_flags: 0,
                                        default_direction: 0,
                                    },
                                );
                                let info = LightingDeviceInfo {
                                    id: format!(
                                        "acer-service:{idx}:{}",
                                        stable_id_hex16(&device.name)
                                    ),
                                    name: device.name.clone(),
                                    kind: if device.device_type == 5 {
                                        "Keyboard".into()
                                    } else {
                                        "Lighting device".into()
                                    },
                                    details: "Acer Lighting Service • LED numbers follow the controller's order; physical key names are unavailable".into(),
                                    leds: leds.clone(),
                                    modes: modes.clone(),
                                };
                                let client_apply = Arc::clone(&client);
                                let client_off = Arc::clone(&client);
                                let expected_name = device.name.clone();
                                let expected_type = device.device_type;
                                let expected_leds = colors.len();
                                let modes_apply = modes;
                                st.pipe_devices
                                    .push((Arc::clone(&client), device, colors.len()));
                                let expected_name_off = expected_name.clone();
                                st.devices.insert(
                                    info.id.clone(),
                                    Arc::new(ControllerDevice {
                                        info,
                                        apply: Box::new(move |settings| {
                                            let _transaction = client_apply.transaction(idx)?;
                                            let live = client_apply.get_device_info(idx)?;
                                            let live_colors = client_apply.get_device_leds(idx)?;
                                            if live.name != expected_name
                                                || live.device_type != expected_type
                                                || live_colors.len() != expected_leds
                                            {
                                                return Err(LightingDeviceError::Io(
                                                    "The lighting device changed identity or LED count.".into(),
                                                ));
                                            }
                                            let follow = ModeKeyLighting::is_follow_mode(settings.mode);
                                            let mode_value = if settings.mode == -1 || follow {
                                                match direct_value {
                                                    Some(v) => v,
                                                    None if follow => live
                                                        .modes
                                                        .iter()
                                                        .find(|m| {
                                                            m.name.eq_ignore_ascii_case("Static")
                                                        })
                                                        .map(|m| m.value)
                                                        .ok_or_else(|| {
                                                            LightingDeviceError::Unsupported(
                                                                "A static lighting effect is unavailable.".into(),
                                                            )
                                                        })?,
                                                    None => {
                                                        return Err(LightingDeviceError::Unsupported(
                                                            "Individual LEDs are not supported by this controller.".into(),
                                                        ));
                                                    }
                                                }
                                            } else {
                                                settings.mode
                                            };
                                            let mode = live
                                                .modes
                                                .iter()
                                                .find(|m| m.value == mode_value)
                                                .ok_or_else(|| {
                                                    LightingDeviceError::Unsupported(
                                                        "The selected hardware effect is unavailable.".into(),
                                                    )
                                                })?;
                                            let bri = scale_range(
                                                settings.brightness as i32,
                                                mode.brightness_min,
                                                mode.brightness_max,
                                            );
                                            let speed = resolve_animation_speed(
                                                settings,
                                                mode.speed_min,
                                                mode.speed_max,
                                            )?;
                                            let dir = modes_apply
                                                .iter()
                                                .find(|m| m.value == settings.mode)
                                                .map_or(mode.direction, |mi| {
                                                    resolve_mode_direction(mi, settings.direction)
                                                });
                                            let packed = LightingSinkHelpers::pack_bbggrr(
                                                parse_color_hex(&settings.color_hex)?,
                                            ) | if settings.random_colors {
                                                0x0100_0000
                                            } else {
                                                0
                                            };
                                            client_apply.set_device_mode(
                                                idx, mode_value, packed, speed, bri, dir,
                                            )?;
                                            if settings.mode == -1
                                                || (follow && direct_value.is_some())
                                            {
                                                let mut led_packed =
                                                    Vec::with_capacity(leds.len());
                                                for led in &leds {
                                                    led_packed.push(LightingSinkHelpers::pack_bbggrr(
                                                        color_for_led(settings, led.index)?,
                                                    ));
                                                }
                                                client_apply.set_device_leds(idx, &led_packed)?;
                                            }
                                            Ok(())
                                        }),
                                        read_brightness: None,
                                        apply_off: Some(Box::new(move || {
                                            let _transaction = client_off.transaction(idx)?;
                                            let live = client_off.get_device_info(idx)?;
                                            let live_colors = client_off.get_device_leds(idx)?;
                                            if live.name != expected_name_off
                                                || live.device_type != expected_type
                                                || live_colors.len() != expected_leds
                                            {
                                                return Err(LightingDeviceError::Io(
                                                    "The lighting device changed identity or LED count.".into(),
                                                ));
                                            }
                                            let off_mode = direct_value
                                                .filter(|&v| live.modes.iter().any(|m| m.value == v))
                                                .or_else(|| {
                                                    live.modes
                                                        .iter()
                                                        .find(|m| {
                                                            m.name.eq_ignore_ascii_case("Static")
                                                        })
                                                        .map(|m| m.value)
                                                })
                                                .or_else(|| live.modes.first().map(|m| m.value))
                                                .ok_or_else(|| {
                                                    LightingDeviceError::Unsupported(
                                                        "No off mode advertised.".into(),
                                                    )
                                                })?;
                                            client_off.set_device_mode(idx, off_mode, 0, 0, 0, 0)?;
                                            if direct_value
                                                .is_some_and(|v| v == off_mode)
                                            {
                                                client_off.set_device_leds(
                                                    idx,
                                                    &vec![0u32; expected_leds],
                                                )?;
                                            }
                                            Ok(())
                                        })),
                                    }),
                                );
                            }
                        }
                        Ok(_) => st
                            .last_diagnostics
                            .push("OEM lighting service returned too many devices.".into()),
                        Err(e) => st
                            .last_diagnostics
                            .push(format!("Acer lighting service discovery: {e}")),
                    }
                }
                Err(e) => st
                    .last_diagnostics
                    .push(format!("Acer lighting service client: {e}")),
            }
        }

        if self.is_windows_dynamic_lighting_active() {
            st.last_diagnostics.push(
                "Windows 11 Dynamic Lighting is enabled; deferring RGB writes while Windows owns lighting."
                    .into(),
            );
        }
    }

    /// Validates and applies `settings` to `device_id`. Returns `Ok(true)` if the
    /// target is a built-in (non-USB) keyboard.
    pub fn apply(
        &self,
        device_id: &str,
        settings: &DeviceLightingConfig,
    ) -> Result<bool, LightingDeviceError> {
        validate_device_lighting_config(settings)?;
        self.ensure_not_owned_by_dynamic_lighting()?;
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.disposed {
            return Err(LightingDeviceError::Closed("OemLightingController"));
        }
        let device = st.devices.get(device_id).cloned().ok_or_else(|| {
            LightingDeviceError::NotFound("Lighting device is no longer available.".into())
        })?;
        drop(st);
        let is_built_in_kb = device.info.kind == "Keyboard" && !device_id.starts_with("usb:");
        if !settings.enabled {
            if let Some(off) = &device.apply_off {
                off()?;
            } else {
                let mut off_cfg = settings.clone();
                off_cfg.brightness = 0;
                off_cfg.color_hex = "#000000".into();
                off_cfg.individual_colors = false;
                (device.apply)(&off_cfg)?;
            }
            return Ok(is_built_in_kb);
        }
        if let Some(fx_id) = settings.software_effect_id.as_deref()
            && !fx_id.trim().is_empty()
        {
            if EffectRegistry::create(fx_id).is_none() {
                return Err(LightingDeviceError::Unsupported(
                    "Lighting effect is not supported by this device.".into(),
                ));
            }
            return Ok(false);
        }
        let mode = device
            .info
            .modes
            .iter()
            .find(|m| m.value == settings.mode)
            .ok_or_else(|| {
                LightingDeviceError::Unsupported(
                    "Lighting effect is not supported by this device.".into(),
                )
            })?;
        if settings.random_colors && !mode.supports_random_colors {
            return Err(LightingDeviceError::Unsupported(
                "Random colors are not supported by this effect.".into(),
            ));
        }
        if let Some(dir) = settings.direction {
            let dirs = LightingModeInfo::directions_for_flags(mode.direction_flags);
            if !dirs.iter().any(|&(v, _)| v == dir) {
                return Err(LightingDeviceError::Unsupported(
                    "Direction is not supported by this effect.".into(),
                ));
            }
        }
        (device.apply)(settings)?;
        Ok(is_built_in_kb)
    }

    pub fn try_get_device_brightness(&self, device_id: &str) -> Option<u8> {
        let _ = self.discover(false).ok()?;
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let dev = st.devices.get(device_id)?.clone();
        drop(st);
        dev.read_brightness.as_ref().and_then(|f| f())
    }

    pub fn apply_keyboard_fallback(
        &self,
        colors: &[LightingRgb],
        brightness: u8,
    ) -> Result<bool, LightingDeviceError> {
        self.discover(false)?;
        self.ensure_not_owned_by_dynamic_lighting()?;
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(kb) = st
            .ec_devices
            .iter()
            .find(|d| d.is_keyboard() && d.led_count > 0 && d.led_count <= colors.len())
            .cloned()
        else {
            return Ok(false);
        };
        drop(st);
        let packed: Vec<u32> = colors[..kb.led_count]
            .iter()
            .map(|&c| LightingSinkHelpers::pack_bbggrr(c))
            .collect();
        kb.apply_colors(&packed, brightness)?;
        Ok(true)
    }

    pub fn apply_keyboard_mode_fallback(
        &self,
        mode: i32,
        color: LightingRgb,
        brightness: u8,
        speed: u8,
        direction: u8,
    ) -> Result<bool, LightingDeviceError> {
        if !(0..=7).contains(&mode) {
            return Ok(false);
        }
        self.discover(false)?;
        self.ensure_not_owned_by_dynamic_lighting()?;
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(kb) = st.ec_devices.iter().find(|d| d.is_keyboard()).cloned() else {
            return Ok(false);
        };
        drop(st);
        kb.apply_mode(
            mode as u8,
            speed.clamp(1, 9),
            brightness,
            direction,
            color.r,
            color.g,
            color.b,
        )?;
        Ok(true)
    }

    /// Clears cached sleep-volatile state across EC, Darfon, and OEM USB transports
    /// so subsequent writes re-verify initialization and platform enablement after resume.
    pub fn reassert_platform_enablement(&self) {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for ec in &st.ec_devices {
            ec.reset_platform_enablement_verification();
        }
        for logo in &st.darfon_logos {
            logo.reset_session_state();
        }
        for bar in &st.darfon_lightbars {
            bar.reset_session_state();
        }
        for usb in &st.usb_devices {
            usb.reset_session_state();
        }
    }

    pub fn describe_active_keyboard_transport(&self) -> String {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.discovered {
            return "undiscovered".into();
        }
        if let Some(kb) = st
            .devices
            .values()
            .map(|d| &d.info)
            .find(|i| i.kind == "Keyboard")
        {
            if kb.id.starts_with("usb:") {
                return format!("USB Per-Key ({})", kb.name);
            }
            if kb.id.starts_with("acer-hid-") {
                return format!("Acer HID ({})", kb.name);
            }
            if kb.id.starts_with("acer-ec-") {
                return format!("EC WMI ({})", kb.name);
            }
            if kb.id.starts_with("acer-service:") {
                return format!("Acer Service ({})", kb.name);
            }
            return kb.name.clone();
        }
        if let Some(fallback) = st.ec_devices.iter().find(|d| d.is_keyboard()) {
            return format!("EC WMI fallback ({})", fallback.name);
        }
        "none".into()
    }

    pub fn verify_keyboard_psee_readback(&self) -> PseeVerificationResult {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let keyboard = st.ec_devices.iter().find(|d| d.is_keyboard()).cloned();
        drop(st);
        match keyboard {
            Some(kb) => kb.verify_psee_readback(),
            None => PseeVerificationResult {
                supported: false,
                verified: false,
                register_value: None,
                summary: "not applicable".into(),
            },
        }
    }

    /// Creates thin [`LightingTransportSink`] adapters reusing already-discovered
    /// transport instances without opening duplicate device handles.
    pub fn create_lighting_sinks(
        &self,
        enek: Option<Arc<EnekRgbClient>>,
        on_keyboard_hardware_applied: Option<Arc<dyn Fn(u8) + Send + Sync>>,
    ) -> Result<Vec<Box<dyn LightingTransportSink>>, LightingDeviceError> {
        self.discover(false)?;
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.disposed {
            return Err(LightingDeviceError::Closed("OemLightingController"));
        }
        let usb_devices = st.usb_devices.clone();
        let darfon_logos = st.darfon_logos.clone();
        let darfon_lightbars = st.darfon_lightbars.clone();
        let hid_devices = st.hid_devices.clone();
        let ec_devices = st.ec_devices.clone();
        let pipe_devices = st.pipe_devices.clone();
        drop(st);
        let mut sinks: Vec<Box<dyn LightingTransportSink>> = Vec::new();
        let mut has_keyboard = false;
        let mut has_cover_logo = false;

        for usb in &usb_devices {
            sinks.push(Box::new(OemUsbPerKeySink::new(Arc::clone(usb))));
            has_keyboard = true;
        }
        if !has_keyboard
            && let Some(client) = &enek
            && client.is_keyboard_available()
        {
            sinks.push(Box::new(EnekZoneKeyboardSink::new(
                Arc::clone(client),
                on_keyboard_hardware_applied.clone(),
            )));
            has_keyboard = true;
        }
        for logo in &darfon_logos {
            sinks.push(Box::new(DarfonCoverLogoSink::new(Arc::clone(logo))));
            has_cover_logo = true;
        }
        for bar in &darfon_lightbars {
            sinks.push(Box::new(DarfonLightbarSink::new(Arc::clone(bar))));
        }
        for hid in &hid_devices {
            if hid.target == 0x21 {
                if has_keyboard {
                    continue;
                }
                has_keyboard = true;
            }
            if hid.target == 0x83 {
                has_cover_logo = true;
            }
            sinks.push(Box::new(AcerHidTransportSink::new(
                Arc::clone(hid),
                on_keyboard_hardware_applied.clone(),
            )));
        }
        for ec in &ec_devices {
            if ec.is_keyboard() {
                if has_keyboard {
                    continue;
                }
                has_keyboard = true;
            }
            if ec.is_logo() && !ec.is_base_logo() {
                has_cover_logo = true;
            }
            sinks.push(Box::new(AcerEcTransportSink::new(
                Arc::clone(ec),
                on_keyboard_hardware_applied.clone(),
            )));
        }
        if !has_cover_logo
            && let Some(client) = &enek
            && client.is_logo_available()
        {
            sinks.push(Box::new(EnekCoverLogoSink::new(Arc::clone(client))));
        }
        for (client, info, led_count) in &pipe_devices {
            sinks.push(Box::new(AcerPipeLightingSink::new(
                Arc::clone(client),
                info,
                *led_count,
            )));
        }
        Ok(sinks)
    }

    pub fn dispose(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.disposed {
            return;
        }
        let devices = std::mem::replace(
            &mut *st,
            ControllerState {
                disposed: true,
                ..Default::default()
            },
        );
        drop(st);
        for usb in &devices.usb_devices {
            usb.dispose();
        }
        for logo in &devices.darfon_logos {
            logo.dispose();
        }
        for bar in &devices.darfon_lightbars {
            bar.dispose();
        }
        for hid in &devices.hid_devices {
            hid.dispose();
        }
        for ec in &devices.ec_devices {
            ec.dispose();
        }
    }
}

impl Drop for OemLightingController {
    fn drop(&mut self) {
        self.dispose();
    }
}

// ── Windows Live Adapters (`preysense_platform::windows`) ─────────────────────

/// Read-only Windows service status check via `Win32::System::Services` (never starts services).
#[cfg(windows)]
pub fn is_windows_service_running(service_name: &str) -> bool {
    use preysense_platform::win32::to_wide_null;
    use preysense_platform::windows::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, SC_MANAGER_CONNECT,
        SC_STATUS_PROCESS_INFO, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS_PROCESS,
    };
    use preysense_platform::windows_core::PCWSTR;

    // SAFETY: Read-only SCM query with SC_MANAGER_CONNECT; handles closed before return.
    let Ok(scm) = (unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) })
    else {
        return false;
    };
    let wide = to_wide_null(service_name);
    // SAFETY: `scm` is valid and `wide` is NUL-terminated.
    let svc = unsafe { OpenServiceW(scm, PCWSTR(wide.as_ptr()), SERVICE_QUERY_STATUS) };
    let Ok(svc) = svc else {
        // SAFETY: Balances successful OpenSCManagerW.
        unsafe {
            let _ = CloseServiceHandle(scm);
        }
        return false;
    };
    let mut ssp = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0u32;
    let buf_len = std::mem::size_of::<SERVICE_STATUS_PROCESS>();
    // SAFETY: `ssp` is valid writable storage of exact size `buf_len`.
    let running = unsafe {
        let slice = std::slice::from_raw_parts_mut(
            (&mut ssp as *mut SERVICE_STATUS_PROCESS).cast::<u8>(),
            buf_len,
        );
        QueryServiceStatusEx(svc, SC_STATUS_PROCESS_INFO, Some(slice), &mut needed).is_ok()
            && ssp.dwCurrentState == SERVICE_RUNNING
    };
    // SAFETY: Balances successful OpenServiceW and OpenSCManagerW.
    unsafe {
        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);
    }
    running
}

/// Owned Win32 named mutex guard (`Global\ECHIDFeatureVID_04F2&PID_XXXX`).
/// Marked `!Send` because Win32 mutex ownership is bound to the acquiring thread.
#[cfg(windows)]
struct Win32MutexGuard {
    handle: preysense_platform::win32::OwnedHandle,
    _not_send: std::marker::PhantomData<*mut ()>,
}

#[cfg(windows)]
impl Win32MutexGuard {
    const fn new(handle: preysense_platform::win32::OwnedHandle) -> Self {
        Self {
            handle,
            _not_send: std::marker::PhantomData,
        }
    }
}

#[cfg(windows)]
impl Drop for Win32MutexGuard {
    fn drop(&mut self) {
        use preysense_platform::windows::Win32::System::Threading::ReleaseMutex;
        // SAFETY: Mutex was acquired by WaitForSingleObject on this thread and cannot be sent across threads.
        unsafe {
            let _ = ReleaseMutex(self.handle.as_raw());
        }
    }
}

/// Live Win32 HID report handle backed by `preysense_platform::windows`.
#[cfg(windows)]
#[derive(Debug)]
pub struct Win32HidReportTransport {
    path: String,
    handle: Option<preysense_platform::win32::OwnedHandle>,
}

#[cfg(windows)]
impl Win32HidReportTransport {
    pub fn open(path: &str, writable: bool) -> Result<Self, LightingDeviceError> {
        use preysense_platform::win32::{OwnedHandle, to_wide_null};
        use preysense_platform::windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
        use preysense_platform::windows::Win32::Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        use preysense_platform::windows_core::PCWSTR;

        let wide = to_wide_null(path);
        let attempts: &[u32] = if writable {
            &[GENERIC_READ.0 | GENERIC_WRITE.0, GENERIC_WRITE.0]
        } else {
            &[0]
        };
        let mut last_err = String::new();
        for &access in attempts {
            // SAFETY: `wide` is NUL-terminated; returned handle is immediately wrapped in OwnedHandle.
            match unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    access,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            } {
                Ok(raw) => {
                    if let Some(handle) = OwnedHandle::new(raw) {
                        return Ok(Self {
                            path: path.to_string(),
                            handle: Some(handle),
                        });
                    }
                }
                Err(e) => last_err = e.to_string(),
            }
        }
        Err(LightingDeviceError::Io(format!(
            "CreateFileW(HID) failed for {path}: {last_err}"
        )))
    }
}

#[cfg(windows)]
impl HidReportTransport for Win32HidReportTransport {
    fn path(&self) -> &str {
        &self.path
    }

    fn get_feature(&mut self, report: &mut [u8]) -> Result<(), LightingDeviceError> {
        use preysense_platform::windows::Win32::Devices::HumanInterfaceDevice::HidD_GetFeature;
        let Some(handle) = &self.handle else {
            return Err(LightingDeviceError::Closed("Win32HidReportTransport"));
        };
        if report.is_empty() {
            return Err(LightingDeviceError::InvalidArgument(
                "feature report buffer cannot be empty".into(),
            ));
        }
        let report_len = u32::try_from(report.len()).map_err(|_| {
            LightingDeviceError::InvalidArgument("feature report buffer exceeds u32::MAX".into())
        })?;
        // SAFETY: `report` is valid writable memory for `report_len` bytes.
        let ok =
            unsafe { HidD_GetFeature(handle.as_raw(), report.as_mut_ptr().cast(), report_len) };
        if ok == 0 {
            return Err(LightingDeviceError::Io(format!(
                "HidD_GetFeature failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(())
    }

    fn set_feature(&mut self, report: &[u8]) -> Result<(), LightingDeviceError> {
        use preysense_platform::windows::Win32::Devices::HumanInterfaceDevice::HidD_SetFeature;
        let Some(handle) = &self.handle else {
            return Err(LightingDeviceError::Closed("Win32HidReportTransport"));
        };
        if report.is_empty() {
            return Err(LightingDeviceError::InvalidArgument(
                "feature report payload cannot be empty".into(),
            ));
        }
        let report_len = u32::try_from(report.len()).map_err(|_| {
            LightingDeviceError::InvalidArgument("feature report payload exceeds u32::MAX".into())
        })?;
        // SAFETY: `report` is valid readable memory for `report_len` bytes.
        let ok = unsafe { HidD_SetFeature(handle.as_raw(), report.as_ptr().cast(), report_len) };
        if ok == 0 {
            return Err(LightingDeviceError::Io(format!(
                "HidD_SetFeature failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(())
    }

    fn write_output(&mut self, report: &[u8]) -> Result<usize, LightingDeviceError> {
        use preysense_platform::windows::Win32::Storage::FileSystem::WriteFile;
        let Some(handle) = &self.handle else {
            return Err(LightingDeviceError::Closed("Win32HidReportTransport"));
        };
        let mut written = 0u32;
        // SAFETY: `report` is valid readable memory for `report.len()` bytes.
        unsafe { WriteFile(handle.as_raw(), Some(report), Some(&mut written), None) }
            .map_err(|e| LightingDeviceError::Io(format!("WriteFile(HID) failed: {e}")))?;
        Ok(written as usize)
    }

    fn is_closed(&self) -> bool {
        self.handle.is_none()
    }

    fn close(&mut self) {
        self.handle = None;
    }
}

/// Live Win32 HID enumeration and opener backed by `preysense_platform::hid` and `HidP_*`.
#[cfg(windows)]
#[derive(Debug, Default)]
pub struct Win32HidTransportOpener;

#[cfg(windows)]
impl HidTransportOpener for Win32HidTransportOpener {
    fn enumerate_paths(&self) -> Result<Vec<String>, LightingDeviceError> {
        let devices = preysense_platform::hid::enumerate_hid_devices(&Default::default())
            .map_err(|e| LightingDeviceError::Io(e.to_string()))?;
        Ok(devices.into_iter().map(|d| d.path).collect())
    }

    fn inspect_collection(
        &self,
        path: &str,
    ) -> Result<Option<HidCollectionMetadata>, LightingDeviceError> {
        use preysense_platform::win32::{OwnedHandle, to_wide_null};
        use preysense_platform::windows::Win32::Devices::HumanInterfaceDevice::{
            HIDD_ATTRIBUTES, HIDP_BUTTON_CAPS, HIDP_CAPS, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS,
            HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetPreparsedData, HidP_Feature,
            HidP_GetButtonCaps, HidP_GetCaps, HidP_GetValueCaps, PHIDP_PREPARSED_DATA,
        };
        use preysense_platform::windows::Win32::Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        use preysense_platform::windows_core::PCWSTR;

        let wide = to_wide_null(path);
        // SAFETY: Zero access opens metadata-only handle even for Windows-exclusive collections.
        let Ok(raw) = (unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }) else {
            return Ok(None);
        };
        let Some(handle) = OwnedHandle::new(raw) else {
            return Ok(None);
        };
        let mut attrs = HIDD_ATTRIBUTES {
            Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        // SAFETY: `attrs.Size` is initialized and `handle` is live.
        if unsafe { HidD_GetAttributes(handle.as_raw(), &mut attrs) } == 0 {
            return Ok(None);
        }
        struct OwnedPreparsedData(PHIDP_PREPARSED_DATA);
        impl Drop for OwnedPreparsedData {
            fn drop(&mut self) {
                // SAFETY: Balances successful `HidD_GetPreparsedData`.
                unsafe {
                    let _ = HidD_FreePreparsedData(self.0);
                }
            }
        }

        let mut preparsed = PHIDP_PREPARSED_DATA::default();
        // SAFETY: Wrapped immediately in `OwnedPreparsedData` so `HidD_FreePreparsedData` always runs.
        if unsafe { HidD_GetPreparsedData(handle.as_raw(), &mut preparsed) } == 0 {
            return Ok(None);
        }
        let preparsed = OwnedPreparsedData(preparsed);
        let mut meta = HidCollectionMetadata {
            path: path.to_string(),
            vendor_id: attrs.VendorID,
            product_id: attrs.ProductID,
            ..Default::default()
        };
        let mut caps = HIDP_CAPS::default();
        // SAFETY: `preparsed.0` was returned by `HidD_GetPreparsedData`.
        let status = unsafe { HidP_GetCaps(preparsed.0, &mut caps) };
        if status == HIDP_STATUS_SUCCESS {
            meta.usage = caps.Usage;
            meta.usage_page = caps.UsagePage;
            meta.input_report_len = caps.InputReportByteLength as usize;
            meta.output_report_len = caps.OutputReportByteLength as usize;
            meta.feature_report_len = caps.FeatureReportByteLength as usize;

            let v_count = caps.NumberFeatureValueCaps;
            if v_count > 0 && v_count <= 256 {
                let mut len = v_count;
                let mut vcaps = vec![HIDP_VALUE_CAPS::default(); len as usize];
                // SAFETY: `vcaps` has capacity `len` elements matching `preparsed.0`.
                if unsafe {
                    HidP_GetValueCaps(HidP_Feature, vcaps.as_mut_ptr(), &mut len, preparsed.0)
                } == HIDP_STATUS_SUCCESS
                {
                    let actual = (len as usize).min(vcaps.len());
                    for vc in &vcaps[..actual] {
                        if vc.UsagePage == EnekRgbProtocol::EXPECTED_USAGE_PAGE {
                            match vc.ReportID {
                                EnekRgbProtocol::ATTRIBUTE_REPORT_ID => meta.has_report_a1 = true,
                                EnekRgbProtocol::REPORT_ID => meta.has_report_a4 = true,
                                _ => {}
                            }
                            if vc.IsRange == 0
                                && vc.ReportCount == 1
                                && vc.BitSize >= 8
                                && vc.BitSize <= 32
                                && vc.BitSize % 8 == 0
                            {
                                // SAFETY: `vc.IsRange == 0` guarantees `NotRange` union variant is active.
                                let usage = unsafe { vc.Anonymous.NotRange.Usage };
                                let entry =
                                    meta.feature_value_widths.entry(vc.ReportID).or_default();
                                if let std::collections::hash_map::Entry::Vacant(slot) =
                                    entry.entry(usage)
                                {
                                    slot.insert((vc.BitSize / 8) as usize);
                                }
                            }
                        }
                    }
                }
            }

            let b_count = caps.NumberFeatureButtonCaps;
            if b_count > 0 && b_count <= 256 {
                let mut len = b_count;
                let mut bcaps = vec![HIDP_BUTTON_CAPS::default(); len as usize];
                // SAFETY: `bcaps` has capacity `len` elements matching `preparsed.0`.
                if unsafe {
                    HidP_GetButtonCaps(HidP_Feature, bcaps.as_mut_ptr(), &mut len, preparsed.0)
                } == HIDP_STATUS_SUCCESS
                {
                    let actual = (len as usize).min(bcaps.len());
                    for bc in &bcaps[..actual] {
                        if bc.UsagePage == EnekRgbProtocol::EXPECTED_USAGE_PAGE {
                            match bc.ReportID {
                                EnekRgbProtocol::ATTRIBUTE_REPORT_ID => meta.has_report_a1 = true,
                                EnekRgbProtocol::REPORT_ID => meta.has_report_a4 = true,
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        drop(preparsed);
        Ok((status == HIDP_STATUS_SUCCESS).then_some(meta))
    }

    fn open_collection(
        &self,
        path: &str,
        writable: bool,
    ) -> Result<Box<dyn HidReportTransport>, LightingDeviceError> {
        Ok(Box::new(Win32HidReportTransport::open(path, writable)?))
    }

    fn acquire_vendor_mutex(
        &self,
        name: &str,
        timeout: Duration,
    ) -> Result<Option<Box<dyn std::any::Any>>, LightingDeviceError> {
        use preysense_platform::win32::{OwnedHandle, to_wide_null};
        use preysense_platform::windows::Win32::Foundation::{
            ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
        };
        use preysense_platform::windows::Win32::System::Threading::{
            OpenMutexW, SYNCHRONIZATION_ACCESS_RIGHTS, WaitForSingleObject,
        };
        use preysense_platform::windows_core::PCWSTR;

        const SYNCHRONIZE: u32 = 0x0010_0000;
        const MUTEX_MODIFY_STATE: u32 = 0x0001;
        let wide = to_wide_null(name);
        // SAFETY: `wide` is NUL-terminated; returned handle is immediately wrapped in OwnedHandle.
        let raw = match unsafe {
            OpenMutexW(
                SYNCHRONIZATION_ACCESS_RIGHTS(SYNCHRONIZE | MUTEX_MODIFY_STATE),
                false,
                PCWSTR(wide.as_ptr()),
            )
        } {
            Ok(h) => h,
            Err(e) => {
                if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() {
                    return Ok(None);
                }
                if e.code() == ERROR_ACCESS_DENIED.to_hresult() {
                    return Err(LightingDeviceError::Io("access denied".into()));
                }
                return Err(LightingDeviceError::Io(format!("OpenMutexW: {e}")));
            }
        };
        let handle = OwnedHandle::new(raw)
            .ok_or_else(|| LightingDeviceError::Io("Invalid Acer USB mutex handle.".into()))?;
        // u32::MAX means INFINITE to WaitForSingleObject.
        let ms = timeout.as_millis().min((u32::MAX - 1) as u128) as u32;
        // SAFETY: `handle` is a valid mutex handle.
        let wait = unsafe { WaitForSingleObject(handle.as_raw(), ms) };
        if wait == WAIT_OBJECT_0 {
            Ok(Some(Box::new(Win32MutexGuard::new(handle))))
        } else if wait == WAIT_ABANDONED {
            // Ownership was transferred, but the last HID batch may be partial.
            // Release here on the acquiring thread and require a fresh init.
            drop(Win32MutexGuard::new(handle));
            Err(LightingDeviceError::Busy(
                "Acer USB lighting mutex abandoned.".into(),
            ))
        } else if wait == WAIT_TIMEOUT {
            Err(LightingDeviceError::Busy(
                "Acer USB lighting mutex busy.".into(),
            ))
        } else {
            Err(LightingDeviceError::Io(format!(
                "WaitForSingleObject(mutex) failed (status=0x{:08X}): {}",
                wait.0,
                std::io::Error::last_os_error()
            )))
        }
    }
}

#[cfg(test)]
mod verified_52109_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[derive(Debug, Default)]
    struct MockTiming {
        now_ms: Mutex<u64>,
        sleeps_ms: Mutex<Vec<u64>>,
    }

    impl MockTiming {
        fn sleeps(&self) -> Vec<u64> {
            self.sleeps_ms.lock().unwrap().clone()
        }

        fn clear_sleeps(&self) {
            self.sleeps_ms.lock().unwrap().clear();
        }
    }

    impl DeviceTiming for MockTiming {
        fn now_ms(&self) -> u64 {
            *self.now_ms.lock().unwrap()
        }

        fn sleep(&self, duration: Duration) {
            let ms = duration.as_millis() as u64;
            *self.now_ms.lock().unwrap() += ms;
            self.sleeps_ms.lock().unwrap().push(ms);
        }
    }

    #[derive(Debug, Default)]
    struct MockHidLog {
        opens: Vec<String>,
        closes: usize,
        outputs: Vec<(String, Vec<u8>)>,
        set_features: Vec<(String, Vec<u8>)>,
        feature_replies: HashMap<(String, u8), Vec<u8>>,
        fail_set_remaining: usize,
        fail_get_remaining: usize,
    }

    #[derive(Debug)]
    struct MockHidTransport {
        path: String,
        closed: bool,
        log: Arc<Mutex<MockHidLog>>,
    }

    impl HidReportTransport for MockHidTransport {
        fn path(&self) -> &str {
            &self.path
        }

        fn get_feature(&mut self, report: &mut [u8]) -> Result<(), LightingDeviceError> {
            if self.closed {
                return Err(LightingDeviceError::Closed("mock"));
            }
            let mut log = self.log.lock().unwrap();
            if log.fail_get_remaining > 0 {
                log.fail_get_remaining -= 1;
                return Err(LightingDeviceError::Io(
                    "injected get_feature failure".into(),
                ));
            }
            let id = report[0];
            if let Some(reply) = log.feature_replies.get(&(self.path.clone(), id)).cloned() {
                let n = report.len().min(reply.len());
                report[..n].copy_from_slice(&reply[..n]);
                Ok(())
            } else {
                Err(LightingDeviceError::NotFound(format!(
                    "no reply for report 0x{id:02X}"
                )))
            }
        }

        fn set_feature(&mut self, report: &[u8]) -> Result<(), LightingDeviceError> {
            if self.closed {
                return Err(LightingDeviceError::Closed("mock"));
            }
            let mut log = self.log.lock().unwrap();
            if log.fail_set_remaining > 0 {
                log.fail_set_remaining -= 1;
                return Err(LightingDeviceError::Io(
                    "injected set_feature failure".into(),
                ));
            }
            log.set_features.push((self.path.clone(), report.to_vec()));
            Ok(())
        }

        fn write_output(&mut self, report: &[u8]) -> Result<usize, LightingDeviceError> {
            if self.closed {
                return Err(LightingDeviceError::Closed("mock"));
            }
            self.log
                .lock()
                .unwrap()
                .outputs
                .push((self.path.clone(), report.to_vec()));
            Ok(report.len())
        }

        fn is_closed(&self) -> bool {
            self.closed
        }

        fn close(&mut self) {
            if !self.closed {
                self.closed = true;
                self.log.lock().unwrap().closes += 1;
            }
        }
    }

    #[derive(Debug, Default)]
    struct MockHidOpener {
        paths: Mutex<Vec<String>>,
        meta: Mutex<HashMap<String, HidCollectionMetadata>>,
        log: Arc<Mutex<MockHidLog>>,
    }

    impl HidTransportOpener for MockHidOpener {
        fn enumerate_paths(&self) -> Result<Vec<String>, LightingDeviceError> {
            Ok(self.paths.lock().unwrap().clone())
        }

        fn inspect_collection(
            &self,
            path: &str,
        ) -> Result<Option<HidCollectionMetadata>, LightingDeviceError> {
            Ok(self.meta.lock().unwrap().get(path).cloned())
        }

        fn open_collection(
            &self,
            path: &str,
            _writable: bool,
        ) -> Result<Box<dyn HidReportTransport>, LightingDeviceError> {
            self.log.lock().unwrap().opens.push(path.to_string());
            Ok(Box::new(MockHidTransport {
                path: path.to_string(),
                closed: false,
                log: Arc::clone(&self.log),
            }))
        }
    }

    #[derive(Debug, Default)]
    struct MockEcTransport {
        calls: Mutex<Vec<(String, EcWmiPayload)>>,
    }

    impl EcWmiTransport for MockEcTransport {
        fn invoke(&self, method: &str, input: EcWmiPayload) -> Result<u64, LightingDeviceError> {
            self.calls.lock().unwrap().push((method.to_string(), input));
            Ok(0)
        }

        fn get_backlight(
            &self,
            _slot: Option<u32>,
        ) -> Result<Option<Vec<u8>>, LightingDeviceError> {
            Ok(None)
        }

        fn invoke_sys_info(&self, _query: u32) -> Result<(), LightingDeviceError> {
            Ok(())
        }

        fn read_logo(&self, _method: &str) -> Result<Option<u64>, LightingDeviceError> {
            Ok(None)
        }
    }

    #[derive(Debug)]
    struct StaticEcSource(EcDiscoverySnapshot);

    impl EcDiscoverySource for StaticEcSource {
        fn probe(&self) -> Result<Option<EcDiscoverySnapshot>, LightingDeviceError> {
            Ok(Some(self.0.clone()))
        }
    }

    #[derive(Debug)]
    struct FakeDynamicLightingProbe {
        enabled: bool,
        queries: AtomicUsize,
    }

    impl FakeDynamicLightingProbe {
        fn new(enabled: bool) -> Self {
            Self {
                enabled,
                queries: AtomicUsize::new(0),
            }
        }
    }

    impl DynamicLightingProbe for FakeDynamicLightingProbe {
        fn is_ambient_lighting_enabled(&self) -> bool {
            self.queries.fetch_add(1, Ordering::Relaxed);
            self.enabled
        }
    }

    fn kyd100_widths() -> BTreeMap<u8, HashMap<u16, usize>> {
        let mut map = BTreeMap::new();
        map.insert(0xA2, HashMap::from([(0x21, 1)]));
        map.insert(
            0xA3,
            HashMap::from([(0x34, 1), (0x32, 1), (0x35, 1), (0x31, 4)]),
        );
        map.insert(
            0xA4,
            HashMap::from([
                (0x21, 1),
                (0x41, 1),
                (0x43, 1),
                (0x42, 1),
                (0x44, 1),
                (0x45, 1),
                (0x46, 1),
                (0x47, 1),
                (0x48, 2),
            ]),
        );
        map
    }

    fn ec_rgb_smbios_type172(kb_zones: u16, kb_color: u16, lightbars: u16) -> Vec<u8> {
        let mut table = vec![
            preysense_defs::smbios_and_lighting::SMBIOS_TYPE,
            15, // header (6) + 3 records (9)
            0,
            0,
            2,
            91,
        ];
        table.push(8);
        table.extend_from_slice(&kb_zones.to_le_bytes());
        table.push(10);
        table.extend_from_slice(&kb_color.to_le_bytes());
        table.push(23);
        table.extend_from_slice(&lightbars.to_le_bytes());
        table.extend_from_slice(&[0, 0]);
        table
    }

    fn ec_standard_signatures() -> BTreeMap<String, EcWmiMethodSignature> {
        let mut sigs = BTreeMap::new();
        sigs.insert(
            "SetGamingKBBacklight".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt8),
                input_is_array: true,
                output_type: Some(EcWmiCimType::UInt32),
                output_is_array: false,
                has_return_status: false,
            },
        );
        sigs.insert(
            "SetGamingRgbKb".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt64),
                input_is_array: false,
                output_type: Some(EcWmiCimType::UInt32),
                output_is_array: false,
                has_return_status: false,
            },
        );
        sigs.insert(
            "SetGamingLED".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt8),
                input_is_array: true,
                output_type: Some(EcWmiCimType::UInt32),
                output_is_array: false,
                has_return_status: false,
            },
        );
        sigs.insert(
            "GetGamingLED".into(),
            EcWmiMethodSignature {
                input_type: Some(EcWmiCimType::UInt32),
                input_is_array: false,
                output_type: Some(EcWmiCimType::UInt8),
                output_is_array: true,
                has_return_status: true,
            },
        );
        sigs
    }

    #[test]
    fn darfon_cover_logo_neon_wire_0x08_and_oem_50ms_15ms_delays() {
        let opener = MockHidOpener::default();
        let timing = Arc::new(MockTiming::default());
        let path = r"\\?\hid#vid_0d62&pid_a00a&col02".to_string();
        opener.paths.lock().unwrap().push(path.clone());
        opener.meta.lock().unwrap().insert(
            path.clone(),
            HidCollectionMetadata {
                path: path.clone(),
                vendor_id: 0x0D62,
                product_id: 0xA00A,
                usage_page: 0xFF01,
                output_report_len: 65,
                feature_report_len: 9,
                ..Default::default()
            },
        );

        let logos = DarfonCoverLogoDevice::discover_with_timing(
            &opener,
            std::slice::from_ref(&path),
            timing.clone(),
        );
        assert_eq!(logos.len(), 1);
        let logo = logos.into_iter().next().unwrap();

        // Neon sends wire byte 0x08 (not 0x05 Snake!), random 0x08, dir+1, with 50 ms inter-report delay.
        logo.apply_mode(DarfonCoverLogoProtocol::MODE_NEON, 90, 0, 0, 0)
            .unwrap();
        assert_eq!(timing.sleeps(), vec![2, 50]);
        let sets = opener.log.lock().unwrap().set_features.clone();
        assert_eq!(sets.len(), 2);
        assert_eq!(sets[0].1[1..8], [0x14, 0x08, 0x00, 0, 0, 0, 0x02]);
        assert_eq!(sets[1].1[1..8], [0x08, 0x00, 0x08, 0x05, 90, 0x08, 0x01]);

        // OFF mode uses 15 ms inter-report delay between 0x14 and 0x08.
        timing.clear_sleeps();
        opener.log.lock().unwrap().set_features.clear();
        logo.apply_mode(DarfonCoverLogoProtocol::MODE_OFF, 0, 0, 0, 0)
            .unwrap();
        assert_eq!(timing.sleeps(), vec![15]);
        let off_sets = opener.log.lock().unwrap().set_features.clone();
        assert_eq!(off_sets[0].1[1..8], [0x14, 0x00, 0x00, 0, 0, 0, 0x00]);
        assert_eq!(off_sets[1].1[1..8], [0x08, 0x00, 0x00, 0x05, 0, 0x00, 0x01]);

        // Static color sends brightness + 3 segments with zero unconditional per-report sleep (v3.4.8.5).
        timing.clear_sleeps();
        logo.apply_uniform_color(0x11, 0x22, 0x33, 80, true)
            .unwrap();
        assert!(timing.sleeps().is_empty());
    }

    #[test]
    fn darfon_milkyway_and_infinitering_discover_and_coexist_on_ph1673() {
        let opener = Arc::new(MockHidOpener::default());
        let timing = Arc::new(MockTiming::default());
        let mw_path = r"\\?\hid#vid_0d62&pid_a00a&col02".to_string();
        let ring_path = r"\\?\hid#vid_0d62&pid_a20a&col02".to_string();
        for (path, pid) in [(&mw_path, 0xA00Au16), (&ring_path, 0xA20Au16)] {
            opener.paths.lock().unwrap().push(path.clone());
            opener.meta.lock().unwrap().insert(
                path.clone(),
                HidCollectionMetadata {
                    path: path.clone(),
                    vendor_id: 0x0D62,
                    product_id: pid,
                    usage_page: 0xFF01,
                    output_report_len: 65,
                    feature_report_len: 9,
                    ..Default::default()
                },
            );
        }

        let controller = OemLightingController::new(LightingControllerBackends {
            hid_opener: Some(opener.clone()),
            timing: Some(timing.clone()),
            ..Default::default()
        })
        .with_product_name("Predator PH16-73")
        .with_dynamic_lighting_probe(Arc::new(FakeDynamicLightingProbe::new(false)));

        let devs = controller.discover(false).unwrap();
        // Cover Logo (A00A) + MilkyWay Lightbar (A00A, target 0x05) + InfiniteRing (A20A, target 0x00).
        assert_eq!(devs.len(), 3);
        assert!(devs.iter().any(|d| d.name == "Cover Logo"));
        let mw = devs.iter().find(|d| d.name == "MilkyWay Lightbar").unwrap();
        let ring = devs.iter().find(|d| d.name == "InfiniteRing").unwrap();
        assert_eq!(mw.leds.len(), 2);
        assert_eq!(ring.leds.len(), 2);

        // Apply static color to MilkyWay (target 0x05) and verify 2 ms init + 20 ms / 20 ms SendColors pacing.
        timing.clear_sleeps();
        opener.log.lock().unwrap().set_features.clear();
        let cfg = DeviceLightingConfig {
            enabled: true,
            mode: DarfonLightbarProtocol::MODE_STATIC as i32,
            color_hex: "#112233".into(),
            brightness: 75,
            ..Default::default()
        };
        controller.apply(&mw.id, &cfg).unwrap();
        assert_eq!(timing.sleeps(), vec![2, 20, 20]);
        let mw_sets = opener.log.lock().unwrap().set_features.clone();
        assert_eq!(mw_sets.len(), 4);
        assert_eq!(mw_sets[3].1[1..8], [0x14, 0x00, 0x05, 0x11, 0x22, 0x33, 0]);

        // Apply hardware mode to InfiniteRing (target 0x00) and verify 2 ms init + 15 ms SetMode pacing.
        timing.clear_sleeps();
        opener.log.lock().unwrap().set_features.clear();
        let mode_cfg = DeviceLightingConfig {
            enabled: true,
            mode: DarfonLightbarProtocol::MODE_BREATHING as i32,
            color_hex: "#AABBCC".into(),
            brightness: 80,
            animation_speed_level: Some(4),
            ..Default::default()
        };
        controller.apply(&ring.id, &mode_cfg).unwrap();
        assert_eq!(timing.sleeps(), vec![2, 15]);
        let ring_sets = opener.log.lock().unwrap().set_features.clone();
        assert_eq!(ring_sets.len(), 2);
        assert_eq!(
            ring_sets[0].1[1..8],
            [0x14, 0x02, 0x00, 0xAA, 0xBB, 0xCC, 0x02]
        );
        assert_eq!(
            ring_sets[1].1[1..8],
            [0x08, 0x00, 0x02, 0x03, 80, 0x00, 0x01]
        );
    }

    #[test]
    fn oem_usb_streaming_uses_one_time_2ms_init_and_zero_per_frame_delays() {
        for (family, pid) in [
            (OemUsbKeyboardFamily::Acer, 0x0117),
            (OemUsbKeyboardFamily::Acer, 0x0119),
            (OemUsbKeyboardFamily::Acer, 0x011A),
            (OemUsbKeyboardFamily::Sunrex, 0x667B),
            (OemUsbKeyboardFamily::Darfon, 0xBA51),
        ] {
            let opener = Arc::new(MockHidOpener::default());
            let timing = Arc::new(MockTiming::default());
            let dev = OemUsbLightingDevice::new(
                format!("usb-{pid:04x}"),
                opener
                    .open_collection(&format!("usb-{pid:04x}"), true)
                    .unwrap(),
                family,
                pid,
                Some(opener.clone()),
                Some(timing.clone()),
            )
            .unwrap();

            // First call includes only the one-time 2 ms USB initialization pause (v3.4.8.5).
            dev.apply_colors(&[], 50).unwrap();
            assert_eq!(timing.sleeps(), vec![2], "first frame {family:?}:{pid:04X}");

            // Steady-state frame has zero artificial per-frame sleep delays.
            timing.clear_sleeps();
            dev.apply_colors(&[], 50).unwrap();
            assert!(
                timing.sleeps().is_empty(),
                "steady frame {family:?}:{pid:04X}"
            );
        }
    }

    #[test]
    fn ec_lightbar_uses_3x65ms_static_commit_and_zero_per_write_or_frame_delay() {
        let tx = Arc::new(MockEcTransport::default());
        let timing = Arc::new(MockTiming::default());
        let caps = AcerEcLightingCapabilities {
            major: 2,
            minor: 91,
            keyboard: true,
            lightbars: true,
            keyboard_zone_count: 4,
        };
        let bar = AcerEcLightingDevice::new(
            caps,
            8, // Rear lightbar
            2,
            EcWmiSchema::default(),
            tx.clone(),
            None,
            false,
            false,
            Some(timing.clone()),
        )
        .unwrap();

        // Wait out any sibling unit test holding the process-wide `ec_transport_gate`
        // (e.g. `stalled_ec_transaction_finishes_before_disposal_restores_owned_psee`).
        let run_uncontended = |mut op: Box<dyn FnMut() -> Result<(), LightingDeviceError>>| {
            for _ in 0..50 {
                match op() {
                    Ok(()) => return,
                    Err(LightingDeviceError::Busy(_)) => {
                        timing.clear_sleeps();
                        std::thread::yield_now();
                    }
                    Err(other) => panic!("unexpected EC error: {other}"),
                }
            }
            panic!("ec_transport_gate remained busy");
        };

        run_uncontended(Box::new(|| {
            bar.apply_colors(&[0x00_11_22_33, 0x00_44_55_66], 90)
        }));
        assert_eq!(timing.sleeps(), vec![65, 65]);

        timing.clear_sleeps();
        run_uncontended(Box::new(|| {
            bar.apply_frame_colors(&[0x00_11_22_33, 0x00_44_55_66], 90)
        }));
        assert!(timing.sleeps().is_empty());

        timing.clear_sleeps();
        run_uncontended(Box::new(|| bar.apply_mode(2, 5, 80, 1, 0x10, 0x20, 0x30)));
        assert_eq!(timing.sleeps(), vec![65, 65]);
    }

    #[test]
    fn kyd100_retries_base_info_and_update_up_to_5x_and_clamps_logo_led_count() {
        let opener = Arc::new(MockHidOpener::default());
        let timing = Arc::new(MockTiming::default());
        let path = r"\\?\hid#kyd100#col01".to_string();
        opener.paths.lock().unwrap().push(path.clone());
        opener.meta.lock().unwrap().insert(
            path.clone(),
            HidCollectionMetadata {
                path: path.clone(),
                usage_page: 0xFF5A,
                feature_report_len: 11,
                has_report_a1: true,
                has_report_a4: true,
                feature_value_widths: kyd100_widths(),
                ..Default::default()
            },
        );
        // Advertise Cover Logo (0x83) reporting led_count == 0 -> must clamp to 1!
        opener.log.lock().unwrap().feature_replies.insert(
            (path.clone(), 0xA1),
            vec![0xA1, 1, 0x83, 0, 0, 0, 0, 0, 0, 0, 0],
        );
        opener.log.lock().unwrap().feature_replies.insert(
            (path.clone(), 0xA3),
            vec![0xA3, 0x83, 1, 5, 0, 0x0F, 0, 0, 0, 0, 0],
        );
        // Fail the first 4 A2 set_feature calls; 5th attempt must succeed after close/reopen + 20 ms backoff.
        opener.log.lock().unwrap().fail_set_remaining = 4;

        let (devs, _diag) = AcerHidLightingDevice::discover_with_shared_opener(
            opener.clone(),
            std::slice::from_ref(&path),
            Some(timing.clone()),
        );
        assert_eq!(devs.len(), 1);
        let logo = &devs[0];
        assert_eq!(logo.target, 0x83);
        assert_eq!(logo.led_count, 1);
        // 4 failed attempts -> 4 closes + 4x 20 ms backoff + 1x 20 ms A2->A3 wait on attempt 5.
        assert_eq!(opener.log.lock().unwrap().closes, 4);
        assert_eq!(timing.sleeps(), vec![20, 20, 20, 20, 20]);

        // Now fail 4 A4 set_feature calls; 5th attempt succeeds with 4 closes, 4 reopens, and 4x 20 ms backoff.
        timing.clear_sleeps();
        opener.log.lock().unwrap().closes = 0;
        opener.log.lock().unwrap().opens.clear();
        opener.log.lock().unwrap().fail_set_remaining = 4;
        logo.apply_colors(&[0x00_33_22_11], 80).unwrap();
        assert_eq!(opener.log.lock().unwrap().closes, 4);
        assert_eq!(opener.log.lock().unwrap().opens.len(), 4);
        assert_eq!(timing.sleeps(), vec![20, 20, 20, 20]);

        // Failing 5 consecutive A4 writes exhausts retries and returns error.
        timing.clear_sleeps();
        opener.log.lock().unwrap().fail_set_remaining = 5;
        assert!(logo.apply_colors(&[0x00_33_22_11], 80).is_err());
        assert_eq!(timing.sleeps(), vec![20, 20, 20, 20]);
    }

    #[test]
    fn windows_dynamic_lighting_check_defers_only_when_enabled_on_dl_models() {
        let enabled_probe = FakeDynamicLightingProbe::new(true);
        let disabled_probe = FakeDynamicLightingProbe::new(false);

        for model in [
            "Predator PH16-73",
            "Predator PH18-73",
            "Predator PH18-I71",
            "Predator PH18-I72",
            "Predator Triton PT14-52T",
        ] {
            assert!(is_dynamic_lighting_owning_device(
                Some(model),
                Some(&enabled_probe)
            ));
            assert!(!is_dynamic_lighting_owning_device(
                Some(model),
                Some(&disabled_probe)
            ));
        }
        assert!(!is_dynamic_lighting_owning_device(
            Some("Predator PH16-72"),
            Some(&enabled_probe)
        ));
        // Read-only registry helper must never panic regardless of host HKCU state.
        let _ = is_windows_dynamic_lighting_enabled();

        // Controller blocks writes when Dynamic Lighting owns PH16-73.
        let opener = Arc::new(MockHidOpener::default());
        let timing = Arc::new(MockTiming::default());
        let path = r"\\?\hid#vid_0d62&pid_a00a&col02".to_string();
        opener.paths.lock().unwrap().push(path.clone());
        opener.meta.lock().unwrap().insert(
            path.clone(),
            HidCollectionMetadata {
                path: path.clone(),
                vendor_id: 0x0D62,
                product_id: 0xA00A,
                usage_page: 0xFF01,
                output_report_len: 65,
                feature_report_len: 9,
                ..Default::default()
            },
        );
        let controller = OemLightingController::new(LightingControllerBackends {
            hid_opener: Some(opener.clone()),
            timing: Some(timing),
            ..Default::default()
        })
        .with_product_name("Predator PH16-73")
        .with_dynamic_lighting_probe(Arc::new(FakeDynamicLightingProbe::new(true)));

        let devs = controller.discover(false).unwrap();
        assert!(!devs.is_empty());
        assert!(controller.is_windows_dynamic_lighting_active());
        assert!(
            controller
                .diagnostics()
                .iter()
                .any(|d| d.contains("Dynamic Lighting"))
        );
        let cfg = DeviceLightingConfig {
            enabled: true,
            mode: DarfonCoverLogoProtocol::MODE_STATIC as i32,
            color_hex: "#00AEC7".into(),
            brightness: 100,
            ..Default::default()
        };
        assert!(matches!(
            controller.apply(&devs[0].id, &cfg),
            Err(LightingDeviceError::Busy(_))
        ));
        assert!(opener.log.lock().unwrap().set_features.is_empty());
    }

    #[test]
    fn rgb_blocklist_rejects_nitro_anv15_41_and_51_while_keeping_psee_models_working() {
        let tx = Arc::new(MockEcTransport::default());
        let smbios = ec_rgb_smbios_type172(4, 2, 1);
        let sigs = ec_standard_signatures();

        for blocked in ["Nitro ANV15-41", "Nitro ANV15-51"] {
            let source = StaticEcSource(EcDiscoverySnapshot {
                smbios_tables: smbios.clone(),
                product_name: Some(blocked.into()),
                board_product: None,
                signatures: sigs.clone(),
                lightbar_capability_reply: Some((0, vec![0, 0, 0, 0, 0, 0x05, 0xFF])),
                logo_behavior_present: false,
                logo_color_present: false,
                transport: tx.clone(),
                physical_memory: None,
            });
            let (devs, diag) =
                AcerEcLightingDevice::discover_with_source(&source, false, false, None);
            assert!(devs.is_empty(), "{blocked} must be excluded from EC RGB");
            assert!(diag.contains("blocklisted"));

            let ctrl = OemLightingController::new(LightingControllerBackends {
                ec_source: Some(Arc::new(source)),
                ..Default::default()
            })
            .with_product_name(blocked);
            assert!(ctrl.discover(false).unwrap().is_empty());
        }

        // PT314-51s (Clubman_TLM) and PHN16-72 (EQE_RTX) continue discovering with PSEE & legacy guards intact.
        let pt314_source = StaticEcSource(EcDiscoverySnapshot {
            smbios_tables: ec_rgb_smbios_type172(3, 2, 0),
            product_name: Some("Predator PT314-51s".into()),
            board_product: Some("Clubman_TLM".into()),
            signatures: sigs.clone(),
            lightbar_capability_reply: None,
            logo_behavior_present: false,
            logo_color_present: false,
            transport: tx.clone(),
            physical_memory: None,
        });
        let (pt314_devs, _) =
            AcerEcLightingDevice::discover_with_source(&pt314_source, false, false, None);
        assert_eq!(pt314_devs.len(), 1);
        assert!(pt314_devs[0].requires_psee_enable);

        let phn1672_source = StaticEcSource(EcDiscoverySnapshot {
            smbios_tables: ec_rgb_smbios_type172(4, 2, 1),
            product_name: Some("Predator PHN16-72".into()),
            board_product: Some("EQE_RTX".into()),
            signatures: sigs,
            lightbar_capability_reply: Some((0, vec![0, 0, 0, 0, 0, 0x05, 0xFF])),
            logo_behavior_present: false,
            logo_color_present: false,
            transport: tx,
            physical_memory: None,
        });
        let (phn1672_devs, phn1672_diag) =
            AcerEcLightingDevice::discover_with_source(&phn1672_source, false, false, None);
        assert_eq!(phn1672_devs.len(), 1); // Keyboard only; legacy lightbar still withheld!
        assert!(phn1672_diag.contains("legacy SetGamingLED lightbar state"));
    }
}
