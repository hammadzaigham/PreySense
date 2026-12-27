//! CPU MSR telemetry, TCC/PROCHOT masks & readback, turbo frequency limits,
//! RAPL/PL1/PL2 MSR+MMIO transactions, factory calibration, advanced OC mailbox
//! planning, and RAII thread affinity scopes.
//!
//! Ported from `IntelTccTempMasks.cs`, `CpuProchotReadback.cs`, `CpuTelemetryReader.cs`,
//! `CpuThermalLimitController.cs`, `CpuTurboFrequencyLimits.cs`, `CpuPowerLimitController.cs`,
//! `CpuAdvancedTuning.cs`, `ThreadAffinityScope.cs`, `DriverFactoryCalibration.cs`,
//! `IntelCpuTemperature.cs`, and `IntelCpuVoltage.cs`.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use preysense_contracts::clock::Clock;
use preysense_platform::windows::Win32::System::SystemInformation::GROUP_AFFINITY;
use preysense_platform::windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadAffinityMask, SetThreadGroupAffinity,
};

use crate::driver_abi::{AcerPowerModeController, CpuDriverBackend, PhysicalMemoryByteAccess};
use crate::eram::{AcerErm4Table, AcpiTableProvider};

// Canonical Intel MSR addresses.
pub const MSR_IA32_TIME_STAMP_COUNTER: u32 = 0x010;
pub const MSR_PLATFORM_INFO: u32 = 0x0CE;
pub const MSR_IA32_MPERF: u32 = 0x0E7;
pub const MSR_IA32_APERF: u32 = 0x0E8;
pub const MSR_IA32_PERF_STATUS: u32 = 0x198;
pub const MSR_IA32_THERM_STATUS: u32 = 0x19C;
pub const MSR_IA32_MISC_ENABLE: u32 = 0x1A0;
pub const MSR_TEMPERATURE_TARGET: u32 = 0x1A2;
pub const MSR_TURBO_RATIO_LIMIT: u32 = 0x1AD;
pub const MSR_PACKAGE_THERM_STAT: u32 = 0x1B1;
pub const MSR_RAPL_POWER_UNIT: u32 = 0x606;
pub const MSR_PKG_POWER_LIMIT: u32 = 0x610;
pub const MSR_PKG_ENERGY_STATUS: u32 = 0x611;
pub const MSR_SECONDARY_TURBO_RATIO_LIMIT: u32 = 0x650;
pub const MSR_PLATFORM_POWER_LIMIT: u32 = 0x65C;

// Live status bits for IA32_THERM_STATUS (0x19C) / IA32_PACKAGE_THERM_STAT (0x1B1).
pub const THERM_STATUS_THERMAL_BIT: u64 = 1 << 0;
/// External PROCHOT# (bit 2) — excluded from Software smoothing bypass!
pub const THERM_STATUS_PROCHOT_BIT: u64 = 1 << 2;
pub const THERM_STATUS_CRITICAL_BIT: u64 = 1 << 4;
pub const THERM_STATUS_THRESHOLD1_BIT: u64 = 1 << 6;
pub const THERM_STATUS_THRESHOLD2_BIT: u64 = 1 << 8;
pub const THERM_STATUS_POWER_LIMIT_BIT: u64 = 1 << 10;

pub const ACTIVE_THROTTLE_STATUS_MASK: u64 = THERM_STATUS_THERMAL_BIT
    | THERM_STATUS_PROCHOT_BIT
    | THERM_STATUS_CRITICAL_BIT
    | THERM_STATUS_THRESHOLD1_BIT
    | THERM_STATUS_THRESHOLD2_BIT
    | THERM_STATUS_POWER_LIMIT_BIT;

/// Live internal package thermal (bit 0) and critical (bit 4) status for Software smoothing bypass.
/// External PROCHOT (bit 2), power-limit, and threshold bits remain diagnostic-only.
pub const SOFTWARE_SMOOTHING_THERMAL_STATUS_MASK: u64 =
    THERM_STATUS_THERMAL_BIT | THERM_STATUS_CRITICAL_BIT;

/// `MSR_TEMPERATURE_TARGET` (0x1A2) BIOS lock bit (bit 31).
pub const TEMPERATURE_TARGET_LOCK_BIT: u64 = 1 << 31;
/// `MSR_PLATFORM_INFO` (0xCE) programmable TCC offset bit (bit 30).
pub const PLATFORM_INFO_PROGRAMMABLE_TCC_OFFSET_BIT: u64 = 1 << 30;

/// Minimum accepted TjMax / effective activation temperature (°C).
pub const MIN_THERMAL_CELSIUS: i32 = 50;
/// Maximum accepted TjMax / effective activation temperature (°C).
pub const MAX_THERMAL_CELSIUS: i32 = 125;
/// Degrees below a verified effective thermal limit where raw upward tracking activates.
pub const IMMEDIATE_RAW_OFFSET_FROM_LIMIT_C: i32 = 5;
/// Default immediate upward raw-tracking ceiling (°C).
pub const DEFAULT_IMMEDIATE_RAW_TEMP_C: i32 = 95;

// RAPL MSR 0x610 bit definitions.
pub const MSR_610_LOCK_BIT: u64 = 1 << 63;
pub const MSR_610_WRITABLE_MASK: u64 = 0x0001_FFFF_00FF_FFFF;
pub const MSR_610_PL1_POWER_MASK: u64 = 0x7FFF;
pub const MSR_610_PL1_ENABLE_BIT: u64 = 1 << 15;
pub const MSR_610_PL1_CLAMP_BIT: u64 = 1 << 16;
pub const MSR_610_PL1_TIME_SHIFT: u32 = 17;
pub const MSR_610_PL1_TIME_MASK: u64 = 0x7F << 17;
pub const MSR_610_PL2_POWER_SHIFT: u32 = 32;
pub const MSR_610_PL2_POWER_MASK: u64 = 0x7FFF << 32;
pub const MSR_610_PL2_ENABLE_BIT: u64 = 1 << 47;
pub const MSR_610_PL2_CLAMP_BIT: u64 = 1 << 48;

// MCHBAR MMIO power limit constants.
pub const MMIO_PL1_OFFSET: u64 = 0x59A0;
pub const MMIO_PL2_OFFSET: u64 = 0x59A4;
pub const MMIO_PL_LOCK_BIT: u32 = 1 << 31;
pub const MMIO_POWER_MASK: u32 = 0x7FFF;
pub const MMIO_ENABLE_BIT: u32 = 1 << 15;
pub const MMIO_CLAMP_BIT: u32 = 1 << 16;
pub const MMIO_TIME_SHIFT: u32 = 17;
pub const MMIO_TIME_MASK: u32 = 0x7F << 17;

pub const MAX_15BIT_RAW_LIMIT: u32 = 0x7FFF;
pub const MMIO_STEP_MW: u32 = 125;
pub const MMIO_MAX_MW: u32 = MAX_15BIT_RAW_LIMIT * MMIO_STEP_MW; // 4,095,875 mW

pub const INFINITE_TAU_SLIDER_VALUE: i32 = 449;
pub const INFINITE_TAU_ENCODED_VALUE: u8 = 0x7F;
pub const FACTORY_TAU_SECONDS: i32 = 56;
pub const TAU_SLIDER_STEPS: &[i32] = &[
    0,
    1,
    2,
    4,
    8,
    16,
    32,
    FACTORY_TAU_SECONDS,
    64,
    128,
    256,
    INFINITE_TAU_SLIDER_VALUE,
];

/// Snaps a Tau value in seconds to the nearest discrete slider notch.
pub fn snap_tau_selection(seconds: i32) -> i32 {
    if seconds >= INFINITE_TAU_SLIDER_VALUE || seconds > 256 {
        return INFINITE_TAU_SLIDER_VALUE;
    }
    let mut best = TAU_SLIDER_STEPS[0];
    let mut best_dist = i32::MAX;
    for &step in TAU_SLIDER_STEPS {
        if step >= INFINITE_TAU_SLIDER_VALUE {
            continue;
        }
        let dist = (step - seconds).abs();
        if dist < best_dist {
            best_dist = dist;
            best = step;
        }
    }
    best
}

/// Model-specific field masks for `MSR_TEMPERATURE_TARGET` and `IA32_[PACKAGE]_THERM_STATUS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IntelTccTempMasks {
    pub tcc_offset: u32,
    pub digital_readout: u32,
    pub pkg_digital_readout: u32,
}

impl IntelTccTempMasks {
    pub const DEFAULT: Self = Self {
        tcc_offset: 0x7F,
        digital_readout: 0xFF,
        pkg_digital_readout: 0xFF,
    };
    pub const NEHALEM: Self = Self {
        tcc_offset: 0,
        digital_readout: 0x7F,
        pkg_digital_readout: 0x7F,
    };
    pub const HASWELL_X: Self = Self {
        tcc_offset: 0x0F,
        digital_readout: 0x7F,
        pkg_digital_readout: 0x7F,
    };
    pub const BROADWELL: Self = Self {
        tcc_offset: 0x3F,
        digital_readout: 0x7F,
        pkg_digital_readout: 0x7F,
    };
    pub const GOLDMONT: Self = Self {
        tcc_offset: 0x7F,
        digital_readout: 0x7F,
        pkg_digital_readout: 0x7F,
    };
    pub const TIGER_LAKE: Self = Self {
        tcc_offset: 0x3F,
        digital_readout: 0xFF,
        pkg_digital_readout: 0xFF,
    };
    pub const SAPPHIRE_RAPIDS: Self = Self {
        tcc_offset: 0x3F,
        digital_readout: 0x7F,
        pkg_digital_readout: 0xFF,
    };

    pub const fn supports_tcc_offset(self) -> bool {
        self.tcc_offset != 0
    }

    pub const fn resolve(family: i32, model: i32) -> Self {
        if family != 6 {
            return Self::DEFAULT;
        }
        match model {
            0x0E | 0x0F | 0x16 | 0x17 | 0x1A | 0x1D | 0x1E | 0x1F | 0x25 | 0x2C | 0x2E | 0x2F
            | 0x2A | 0x2D | 0x3A | 0x3C | 0x45 | 0x46 | 0x1C | 0x26 | 0x27 | 0x35 | 0x36 => {
                Self::NEHALEM
            }
            0x3E | 0x3F | 0x56 | 0x4F | 0x55 => Self::HASWELL_X,
            0x3D | 0x47 | 0x4E | 0x5E | 0x8E | 0x9E | 0xA5 | 0xA6 | 0x66 | 0x6A | 0x6C | 0x7D
            | 0x7E | 0x9D | 0xA7 | 0x8A | 0x37 | 0x4A | 0x4D | 0x5A | 0x5D | 0x4C | 0x75 | 0x86
            | 0x96 | 0x9C | 0x57 | 0x85 => Self::BROADWELL,
            0x5C | 0x5F | 0x7A => Self::GOLDMONT,
            0x8C | 0x8D | 0x97 | 0x9A | 0xB7 | 0xBA | 0xBF | 0xBE => Self::TIGER_LAKE,
            0x8F | 0xCF => Self::SAPPHIRE_RAPIDS,
            _ => Self::DEFAULT,
        }
    }

    /// Rejects unknown CPUs whose read-only masks are only inferred from the default.
    pub fn resolve_writable(family: i32, model: i32) -> Option<Self> {
        if family != 6 {
            return None;
        }
        let masks = Self::resolve(family, model);
        let known_default = matches!(
            model,
            0x5C | 0x5F | 0x7A | 0xAA | 0xAC | 0xBD | 0xC5 | 0xC6 | 0xCC
        );
        (masks.supports_tcc_offset() && (masks != Self::DEFAULT || known_default)).then_some(masks)
    }

    pub fn try_get_intel_family_model() -> Option<(i32, i32)> {
        #[cfg(target_arch = "x86_64")]
        {
            let leaf0 = core::arch::x86_64::__cpuid(0);
            if leaf0.ebx != 0x756E_6547 || leaf0.edx != 0x4965_6E69 || leaf0.ecx != 0x6C65_746E {
                return None;
            }
            let eax = core::arch::x86_64::__cpuid(1).eax;
            let base_family = ((eax >> 8) & 0xF) as i32;
            let base_model = ((eax >> 4) & 0xF) as i32;
            let ext_model = ((eax >> 16) & 0xF) as i32;
            let ext_family = ((eax >> 20) & 0xFF) as i32;
            let family = if base_family == 0xF {
                base_family + ext_family
            } else {
                base_family
            };
            let model = if base_family == 0x6 || base_family == 0xF {
                base_model + (ext_model << 4)
            } else {
                base_model
            };
            Some((family, model))
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            None
        }
    }

    pub fn resolve_for_current_cpu() -> Self {
        Self::try_get_intel_family_model()
            .map(|(f, m)| Self::resolve(f, m))
            .unwrap_or(Self::DEFAULT)
    }
}

/// Read-only snapshot of Intel TCC activation temperature decoded from MSR `0x1A2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProchotSnapshot {
    pub offset_celsius: i32,
    pub tj_max_celsius: i32,
    pub locked: bool,
    pub tcc_offset_mask: u32,
}

impl ProchotSnapshot {
    pub const fn activation_temperature_celsius(self) -> i32 {
        self.tj_max_celsius - self.offset_celsius
    }
}

/// Read-only decoder/reader for `MSR_TEMPERATURE_TARGET` (`0x1A2`).
#[derive(Debug, Default)]
pub struct CpuProchotReadback;

impl CpuProchotReadback {
    pub const TEMPERATURE_TARGET_MSR: u32 = MSR_TEMPERATURE_TARGET;
    pub const LOCK_BIT: u64 = TEMPERATURE_TARGET_LOCK_BIT;
    pub const MIN_THERMAL_C: i32 = MIN_THERMAL_CELSIUS;
    pub const MAX_THERMAL_C: i32 = MAX_THERMAL_CELSIUS;

    /// Decodes TjMax and TCC offset using `masks` with 50–125 °C sanity checks.
    /// BIOS lock bit 31 never prevents reading and is never masked into the offset.
    pub fn try_decode(
        temperature_target_raw: u64,
        masks: IntelTccTempMasks,
    ) -> Option<ProchotSnapshot> {
        let tj_max = ((temperature_target_raw >> 16) & 0xFF) as i32;
        if !(MIN_THERMAL_CELSIUS..=MAX_THERMAL_CELSIUS).contains(&tj_max) {
            return None;
        }
        let offset = if masks.supports_tcc_offset() {
            ((temperature_target_raw >> 24) & (masks.tcc_offset as u64)) as i32
        } else {
            0
        };
        if offset < 0 || offset >= tj_max {
            return None;
        }
        let activation = tj_max - offset;
        if !(MIN_THERMAL_CELSIUS..=MAX_THERMAL_CELSIUS).contains(&activation) {
            return None;
        }
        Some(ProchotSnapshot {
            offset_celsius: offset,
            tj_max_celsius: tj_max,
            locked: (temperature_target_raw & Self::LOCK_BIT) != 0,
            tcc_offset_mask: masks.tcc_offset,
        })
    }

    pub fn read(
        backend: &dyn CpuDriverBackend,
        masks: Option<IntelTccTempMasks>,
    ) -> Option<ProchotSnapshot> {
        if !backend.is_initialized() {
            return None;
        }
        let raw = backend.read_msr(Self::TEMPERATURE_TARGET_MSR)?;
        Self::try_decode(
            raw,
            masks.unwrap_or_else(IntelTccTempMasks::resolve_for_current_cpu),
        )
    }
}

/// Pure Intel temperature decoding helpers.
#[derive(Debug, Default)]
pub struct IntelCpuTemperature;

impl IntelCpuTemperature {
    pub fn decode_tj_max_celsius(temperature_target: u64) -> Option<i32> {
        let tj_max = ((temperature_target >> 16) & 0xFF) as i32;
        (MIN_THERMAL_CELSIUS..=MAX_THERMAL_CELSIUS)
            .contains(&tj_max)
            .then_some(tj_max)
    }

    pub fn decode_package_temperature(
        target: u64,
        thermal_status: u64,
        masks: IntelTccTempMasks,
    ) -> Option<i32> {
        if (thermal_status & (1 << 31)) == 0 {
            return None;
        }
        let tj_max = Self::decode_tj_max_celsius(target)?;
        let distance = ((thermal_status >> 16) & (masks.pkg_digital_readout as u64)) as i32;
        let temp = tj_max - distance;
        (temp > 0 && temp <= MAX_THERMAL_CELSIUS).then_some(temp)
    }

    pub fn resolve_immediate_raw_temp_c(
        effective_thermal_limit_c: Option<i32>,
        default_ceiling_c: i32,
    ) -> i32 {
        if let Some(limit) = effective_thermal_limit_c
            && (MIN_THERMAL_CELSIUS..=MAX_THERMAL_CELSIUS).contains(&limit)
        {
            return default_ceiling_c.min(limit - IMMEDIATE_RAW_OFFSET_FROM_LIMIT_C);
        }
        default_ceiling_c
    }
}

/// Arrow Lake MSR-reported core VID (not measured motherboard Vcore).
#[derive(Debug, Default)]
pub struct IntelCpuVoltage;

impl IntelCpuVoltage {
    pub const fn is_supported_model(family: i32, model: i32) -> bool {
        family == 6 && matches!(model, 0xC5 | 0xC6)
    }

    pub fn decode_perf_status(raw: u64) -> Option<f32> {
        let volts = ((raw >> 32) & 0xFFFF) as f32 / 8192.0;
        (volts > 0.0 && volts <= 2.5).then_some(volts)
    }
}

/// RAII scope pinning the current thread to a logical processor across Windows processor groups.
pub struct ThreadAffinityScope {
    affinity_applied: bool,
    use_group_affinity: bool,
    previous_group_affinity: GROUP_AFFINITY,
    previous_legacy_mask: usize,
}

impl fmt::Debug for ThreadAffinityScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThreadAffinityScope")
            .field("is_pinned", &self.affinity_applied)
            .field("use_group_affinity", &self.use_group_affinity)
            .finish()
    }
}

impl ThreadAffinityScope {
    pub fn pin(logical_processor_index: Option<usize>) -> Self {
        let mut scope = Self {
            affinity_applied: false,
            use_group_affinity: false,
            previous_group_affinity: GROUP_AFFINITY::default(),
            previous_legacy_mask: 0,
        };
        let Some(core_index) = logical_processor_index else {
            return scope;
        };

        let group = (core_index / 64) as u16;
        let index_in_group = core_index % 64;
        let mask = 1usize << index_in_group;
        let new_aff = GROUP_AFFINITY {
            Mask: mask,
            Group: group,
            Reserved: [0; 3],
        };
        let mut prev_group = GROUP_AFFINITY::default();

        // SAFETY: GetCurrentThread returns the pseudo-handle for the current thread;
        // SetThreadGroupAffinity receives valid initialized stack structures.
        let group_ok = unsafe {
            let thread = GetCurrentThread();
            SetThreadGroupAffinity(thread, &new_aff, Some(&mut prev_group)).as_bool()
        };
        if group_ok {
            scope.previous_group_affinity = prev_group;
            scope.use_group_affinity = true;
            scope.affinity_applied = true;
            return scope;
        }

        if group == 0 {
            // SAFETY: Valid pseudo-handle and single-bit affinity mask within group 0.
            let prev = unsafe { SetThreadAffinityMask(GetCurrentThread(), mask) };
            if prev != 0 {
                scope.previous_legacy_mask = prev;
                scope.use_group_affinity = false;
                scope.affinity_applied = true;
            }
        }
        scope
    }

    pub fn is_pinned(&self) -> bool {
        self.affinity_applied
    }
}

impl Drop for ThreadAffinityScope {
    fn drop(&mut self) {
        if !self.affinity_applied {
            return;
        }
        if self.use_group_affinity {
            // SAFETY: Restoring previously captured GROUP_AFFINITY on the current thread.
            let _ = unsafe {
                SetThreadGroupAffinity(GetCurrentThread(), &self.previous_group_affinity, None)
            };
        } else if self.previous_legacy_mask != 0 {
            // SAFETY: Restoring previously captured legacy affinity mask on the current thread.
            let _ = unsafe { SetThreadAffinityMask(GetCurrentThread(), self.previous_legacy_mask) };
        }
        self.affinity_applied = false;
    }
}

/// CPU turbo and base frequency limits (`0x1AD`, `0x650`, `0xCE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CpuTurboFrequencyLimits {
    pub performance_mhz: Option<u32>,
    pub efficiency_mhz: Option<u32>,
    pub performance_base_mhz: Option<u32>,
    pub efficiency_base_mhz: Option<u32>,
}

impl CpuTurboFrequencyLimits {
    pub fn read_for_family_model(
        backend: &dyn CpuDriverBackend,
        family: i32,
        model: i32,
        is_hybrid: bool,
    ) -> Self {
        let mut out = Self::default();
        if backend.is_initialized()
            && family == 6
            && matches!(
                model,
                0x97 | 0x9A | 0xB7 | 0xBA | 0xBF | 0xAA | 0xAC | 0xC5 | 0xC6
            )
        {
            out.performance_mhz = Self::read_ratio_mhz(backend, MSR_TURBO_RATIO_LIMIT);
            if is_hybrid {
                out.efficiency_mhz = Self::read_ratio_mhz(backend, MSR_SECONDARY_TURBO_RATIO_LIMIT);
            }
            if let Some(info) = backend.read_msr(MSR_PLATFORM_INFO) {
                let base_ratio = ((info >> 8) & 0xFF) as u32;
                if base_ratio > 0 && base_ratio <= 100 {
                    out.performance_base_mhz = Some(base_ratio * 100);
                }
            }
        }
        out
    }

    fn read_ratio_mhz(backend: &dyn CpuDriverBackend, register: u32) -> Option<u32> {
        let raw = backend.read_msr(register)?;
        let ratio = (raw & 0xFF) as u32;
        (ratio > 0 && ratio <= 100).then_some(ratio * 100)
    }

    pub fn map_base_frequencies_by_class(
        logical_classes: &HashMap<usize, u8>,
        logical_max_mhz: &HashMap<usize, u32>,
        is_hybrid: bool,
    ) -> (Option<u32>, Option<u32>) {
        if logical_max_mhz.is_empty() {
            return (None, None);
        }
        if !is_hybrid {
            let first = logical_max_mhz.values().copied().find(|&v| v > 0);
            return (first, None);
        }
        if logical_classes.is_empty() {
            return (None, None);
        }
        let max_cls = *logical_classes.values().max().unwrap();
        let min_cls = *logical_classes.values().min().unwrap();
        if max_cls == min_cls {
            return (None, None);
        }
        let mut perf = None;
        let mut eff = None;
        for (&proc_idx, &mhz) in logical_max_mhz {
            if let Some(&cls) = logical_classes.get(&proc_idx) {
                if cls == max_cls {
                    perf = perf.or(Some(mhz));
                } else if cls == min_cls {
                    eff = eff.or(Some(mhz));
                }
            }
        }
        (perf, eff)
    }
}

/// Active and wall-time effective CPU frequency sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrequencySample {
    pub active_frequency_mhz: u32,
    pub effective_frequency_mhz: u32,
    pub active_ratio_percent: f64,
}

#[derive(Debug, Default)]
struct RaplEnergyState {
    initialized: bool,
    energy_unit_joules: f64,
    last_energy_status: u32,
    last_timestamp_ns: Option<u64>,
}

/// Package thermal status reading returned by [`CpuTelemetryReader::read_package_thermal_status`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PackageThermalStatus {
    pub temperature_c: Option<i32>,
    pub throttle_reasons: Option<u64>,
    pub tj_max_c: Option<i32>,
    pub effective_thermal_limit_c: Option<i32>,
}

/// Authoritative CPU telemetry reader using MSR backends with rollover-safe RAPL deltas.
pub struct CpuTelemetryReader {
    clock: Arc<dyn Clock>,
    masks: IntelTccTempMasks,
    has_known_tcc_offset_width: bool,
    rapl: Mutex<RaplEnergyState>,
    cached_target: Mutex<Option<(u64, u64, u64)>>, // (raw, timestamp_ns, generation)
    target_generation: Mutex<u64>,
}

impl fmt::Debug for CpuTelemetryReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuTelemetryReader")
            .field("masks", &self.masks)
            .finish()
    }
}

impl CpuTelemetryReader {
    const TARGET_REFRESH_NS: u64 = 2_000_000_000;

    pub fn new(
        clock: Arc<dyn Clock>,
        masks: IntelTccTempMasks,
        has_known_tcc_offset_width: bool,
    ) -> Self {
        Self {
            clock,
            masks,
            has_known_tcc_offset_width,
            rapl: Mutex::new(RaplEnergyState::default()),
            cached_target: Mutex::new(None),
            target_generation: Mutex::new(0),
        }
    }

    pub fn decode_package_throttle_reasons(package_therm_status_raw: u64) -> u64 {
        package_therm_status_raw & ACTIVE_THROTTLE_STATUS_MASK
    }

    /// True only when internal package thermal (bit 0) or critical (bit 4) status is asserted.
    /// External PROCHOT (bit 2) MUST be excluded from Software smoothing bypass.
    pub fn has_active_thermal_status(throttle_reasons: Option<u64>) -> bool {
        throttle_reasons.is_some_and(|r| (r & SOFTWARE_SMOOTHING_THERMAL_STATUS_MASK) != 0)
    }

    pub fn invalidate_temperature_target_cache(&self) {
        let mut g = self
            .target_generation
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *g = g.wrapping_add(1);
    }

    /// Reads instantaneous CPU package power (W) using RAPL MSR `0x611` and `0x606`.
    /// Handles 32-bit wrap-around cleanly and rejects zero deltas or out-of-range spikes.
    pub fn read_package_power_watts(&self, backend: &dyn CpuDriverBackend) -> Option<f32> {
        if !backend.is_initialized() {
            return None;
        }
        let mut state = preysense_platform::try_lock_unpoisoned(&self.rapl)?;
        if !state.initialized {
            let unit_raw = backend.read_msr(MSR_RAPL_POWER_UNIT)?;
            let esu = ((unit_raw >> 8) & 0x1F) as u32;
            state.energy_unit_joules = 1.0 / ((1u64 << esu) as f64);
            state.initialized = true;
        }

        let energy_raw = backend.read_msr(MSR_PKG_ENERGY_STATUS)?;
        let current_energy = energy_raw as u32;
        let now_ns = self.clock.monotonic_nanos();

        let Some(prev_ns) = state.last_timestamp_ns else {
            state.last_energy_status = current_energy;
            state.last_timestamp_ns = Some(now_ns);
            return None;
        };

        let elapsed_s = (now_ns.saturating_sub(prev_ns)) as f64 / 1_000_000_000.0;
        if elapsed_s < 0.05 {
            return None;
        }
        if elapsed_s > 60.0 {
            state.last_energy_status = current_energy;
            state.last_timestamp_ns = Some(now_ns);
            return None;
        }

        let delta = current_energy.wrapping_sub(state.last_energy_status);
        state.last_energy_status = current_energy;
        state.last_timestamp_ns = Some(now_ns);
        if delta == 0 {
            return None;
        }

        let joules = delta as f64 * state.energy_unit_joules;
        let watts = (((joules / elapsed_s) * 10.0).round_ties_even() / 10.0) as f32;
        if !watts.is_finite() || watts <= 0.0 || watts >= 500.0 {
            return None;
        }
        Some(watts)
    }

    pub fn read_package_thermal_status(
        &self,
        backend: &dyn CpuDriverBackend,
    ) -> PackageThermalStatus {
        if !backend.is_initialized() {
            return PackageThermalStatus::default();
        }
        let thermal_raw = backend.read_msr(MSR_PACKAGE_THERM_STAT);
        let throttle_reasons = thermal_raw.map(Self::decode_package_throttle_reasons);

        let generation = *self
            .target_generation
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now_ns = self.clock.monotonic_nanos();
        let target_raw = {
            let Some(mut cache) = preysense_platform::try_lock_unpoisoned(&self.cached_target)
            else {
                return PackageThermalStatus {
                    throttle_reasons,
                    ..PackageThermalStatus::default()
                };
            };
            let valid = cache.and_then(|(raw, at, g)| {
                (g == generation && now_ns.saturating_sub(at) < Self::TARGET_REFRESH_NS)
                    .then_some(raw)
            });
            if let Some(raw) = valid {
                raw
            } else {
                let Some(fresh) = backend.read_msr(MSR_TEMPERATURE_TARGET) else {
                    *cache = None;
                    return PackageThermalStatus {
                        throttle_reasons,
                        ..PackageThermalStatus::default()
                    };
                };
                // Re-check generation after reading 0x1A2 so a concurrent cache invalidation
                // cannot be overwritten by a stale target sample.
                let latest_gen = *self
                    .target_generation
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if latest_gen != generation {
                    return PackageThermalStatus {
                        throttle_reasons,
                        ..PackageThermalStatus::default()
                    };
                }
                *cache = Some((fresh, now_ns, generation));
                fresh
            }
        };

        let tj_max_c = IntelCpuTemperature::decode_tj_max_celsius(target_raw);
        let activation = CpuProchotReadback::try_decode(target_raw, self.masks)
            .map(|s| s.activation_temperature_celsius());
        let effective_thermal_limit_c =
            if !self.has_known_tcc_offset_width && activation.is_some_and(|v| v < 70) {
                None
            } else {
                activation
            };
        let temperature_c = thermal_raw.and_then(|t| {
            IntelCpuTemperature::decode_package_temperature(target_raw, t, self.masks)
        });

        PackageThermalStatus {
            temperature_c,
            throttle_reasons,
            tj_max_c,
            effective_thermal_limit_c,
        }
    }

    /// Pure calculation helper computing active and wall-time effective frequencies.
    pub fn compute_frequency_sample(
        delta_aperf: u64,
        delta_mperf: u64,
        delta_tsc: u64,
        elapsed_sec: f64,
        reference_clock_mhz: f64,
    ) -> Option<FrequencySample> {
        if reference_clock_mhz <= 0.0 || elapsed_sec <= 0.0 {
            return None;
        }
        if delta_mperf == 0 {
            return Some(FrequencySample {
                active_frequency_mhz: 0,
                effective_frequency_mhz: 0,
                active_ratio_percent: 0.0,
            });
        }
        if delta_tsc == 0 {
            return None;
        }
        let active_mhz = (reference_clock_mhz * (delta_aperf as f64 / delta_mperf as f64))
            .round_ties_even()
            .clamp(0.0, 10_000.0) as u32;
        let c0 = (delta_mperf as f64 / delta_tsc as f64).clamp(0.0, 1.0);
        let eff_mhz = (active_mhz as f64 * c0)
            .round_ties_even()
            .clamp(0.0, 10_000.0) as u32;
        Some(FrequencySample {
            active_frequency_mhz: active_mhz,
            effective_frequency_mhz: eff_mhz,
            active_ratio_percent: (c0 * 10_000.0).round_ties_even() / 100.0,
        })
    }
}

/// Snapshot of RAPL MSR `0x610` / `0x65C` power limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PowerLimitsSnapshot {
    pub success: bool,
    pub pl1_watts: i32,
    pub pl2_watts: i32,
    pub pl1_enabled: bool,
    pub pl2_enabled: bool,
    pub pl1_clamped: bool,
    pub pl2_clamped: bool,
    pub pl1_tau_raw: u8,
    pub msr_locked: bool,
    pub raw_msr_value: u64,
}

/// Snapshot of MCHBAR MMIO `+0x59A0`/`+0x59A4` power limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MmioPowerLimitsSnapshot {
    pub success: bool,
    pub pl1_watts: i32,
    pub pl2_watts: i32,
    pub pl1_mw: u32,
    pub pl2_mw: u32,
    pub pl1_enabled: bool,
    pub pl2_enabled: bool,
    pub pl1_clamped: bool,
    pub pl2_clamped: bool,
    pub pl1_tau_raw: u8,
    pub mmio_locked: bool,
    pub raw_reg1: u32,
    pub raw_reg2: u32,
}

/// Outcome of a coordinated MSR + MMIO power-limit transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CombinedTransactionResult {
    pub success: bool,
    pub msr_updated: bool,
    pub mmio_updated: bool,
    pub rollback_attempted: bool,
    pub rollback_succeeded: bool,
    pub status: String,
}

/// Controller for CPU RAPL MSR `0x610` and MCHBAR MMIO `0x59A0`/`0x59A4` power limits.
#[derive(Debug, Default)]
pub struct CpuPowerLimitController;

impl CpuPowerLimitController {
    pub fn read_msr_power_limits(backend: &dyn CpuDriverBackend) -> PowerLimitsSnapshot {
        Self::read_rapl_style_msr(backend, MSR_PKG_POWER_LIMIT)
    }

    pub fn read_msr_platform_power_limits(backend: &dyn CpuDriverBackend) -> PowerLimitsSnapshot {
        Self::read_rapl_style_msr(backend, MSR_PLATFORM_POWER_LIMIT)
    }

    fn read_rapl_style_msr(backend: &dyn CpuDriverBackend, msr: u32) -> PowerLimitsSnapshot {
        if !backend.is_initialized() {
            return PowerLimitsSnapshot::default();
        }
        let (Some(unit_raw), Some(raw_msr)) =
            (backend.read_msr(MSR_RAPL_POWER_UNIT), backend.read_msr(msr))
        else {
            return PowerLimitsSnapshot::default();
        };
        let power_unit = 2.0_f64.powi(-((unit_raw & 0xF) as i32));
        let pl1_raw = (raw_msr & MSR_610_PL1_POWER_MASK) as f64;
        let pl2_raw = ((raw_msr & MSR_610_PL2_POWER_MASK) >> 32) as f64;
        PowerLimitsSnapshot {
            success: true,
            pl1_watts: (pl1_raw * power_unit).round_ties_even() as i32,
            pl2_watts: (pl2_raw * power_unit).round_ties_even() as i32,
            pl1_enabled: (raw_msr & MSR_610_PL1_ENABLE_BIT) != 0,
            pl2_enabled: (raw_msr & MSR_610_PL2_ENABLE_BIT) != 0,
            pl1_clamped: (raw_msr & MSR_610_PL1_CLAMP_BIT) != 0,
            pl2_clamped: (raw_msr & MSR_610_PL2_CLAMP_BIT) != 0,
            pl1_tau_raw: ((raw_msr & MSR_610_PL1_TIME_MASK) >> MSR_610_PL1_TIME_SHIFT) as u8,
            msr_locked: (raw_msr & MSR_610_LOCK_BIT) != 0,
            raw_msr_value: raw_msr,
        }
    }

    pub fn read_mmio_power_limits(
        backend: &dyn CpuDriverBackend,
        mchbar_base: u64,
    ) -> MmioPowerLimitsSnapshot {
        if mchbar_base == 0 || !backend.is_initialized() {
            return MmioPowerLimitsSnapshot::default();
        }
        let (Some(reg1), Some(reg2)) = (
            backend.read_physical_dword(mchbar_base + MMIO_PL1_OFFSET),
            backend.read_physical_dword(mchbar_base + MMIO_PL2_OFFSET),
        ) else {
            return MmioPowerLimitsSnapshot::default();
        };
        let pl1_mw = (reg1 & MMIO_POWER_MASK) * MMIO_STEP_MW;
        let pl2_mw = (reg2 & MMIO_POWER_MASK) * MMIO_STEP_MW;
        MmioPowerLimitsSnapshot {
            success: true,
            pl1_watts: (pl1_mw as f64 / 1000.0).round_ties_even() as i32,
            pl2_watts: (pl2_mw as f64 / 1000.0).round_ties_even() as i32,
            pl1_mw,
            pl2_mw,
            pl1_enabled: (reg1 & MMIO_ENABLE_BIT) != 0,
            pl2_enabled: (reg2 & MMIO_ENABLE_BIT) != 0,
            pl1_clamped: (reg1 & MMIO_CLAMP_BIT) != 0,
            pl2_clamped: (reg2 & MMIO_CLAMP_BIT) != 0,
            pl1_tau_raw: ((reg1 & MMIO_TIME_MASK) >> MMIO_TIME_SHIFT) as u8,
            mmio_locked: (reg2 & MMIO_PL_LOCK_BIT) != 0,
            raw_reg1: reg1,
            raw_reg2: reg2,
        }
    }

    /// Encodes a RAPL time window in seconds into its 7-bit `(F << 5) | Y` representation.
    /// Encoded `0` is avoided because it is a no-op on Intel platforms; `<= 0` returns `0x01`.
    pub fn encode_tau(seconds: f64, units: u64) -> u8 {
        if seconds <= 0.0 {
            return 0x01;
        }
        if seconds >= INFINITE_TAU_SLIDER_VALUE as f64 {
            return INFINITE_TAU_ENCODED_VALUE;
        }
        let time_unit_exp = ((units >> 16) & 0xF) as i32;
        let time_unit = 2.0_f64.powi(-time_unit_exp);
        let mut best_error = f64::MAX;
        let mut best = 0x01u8;
        for encoded in 1u8..128 {
            let y = (encoded & 0x1F) as i32;
            let f = ((encoded >> 5) & 0x03) as f64;
            let actual = 2.0_f64.powi(y) * (1.0 + f / 4.0) * time_unit;
            let err = (actual - seconds).abs();
            if err < best_error {
                best_error = err;
                best = encoded;
            }
        }
        best
    }

    pub fn decode_tau(encoded_tau: u8, units: u64) -> f64 {
        let time_unit_exp = ((units >> 16) & 0xF) as i32;
        let time_unit = 2.0_f64.powi(-time_unit_exp);
        let y = (encoded_tau & 0x1F) as i32;
        let f = ((encoded_tau >> 5) & 0x03) as f64;
        2.0_f64.powi(y) * (1.0 + f / 4.0) * time_unit
    }

    pub fn rollback_msr_verified(backend: &dyn CpuDriverBackend, original_msr: u64) -> bool {
        if !backend.write_msr(MSR_PKG_POWER_LIMIT, original_msr) {
            return false;
        }
        backend.read_msr(MSR_PKG_POWER_LIMIT).is_some_and(|rb| {
            (rb & MSR_610_WRITABLE_MASK) == (original_msr & MSR_610_WRITABLE_MASK)
        })
    }

    pub fn rollback_mmio_verified(
        backend: &dyn CpuDriverBackend,
        mchbar_base: u64,
        orig1: u32,
        orig2: u32,
    ) -> bool {
        if !backend.write_physical_dword(mchbar_base + MMIO_PL1_OFFSET, orig1)
            || !backend.write_physical_dword(mchbar_base + MMIO_PL2_OFFSET, orig2)
        {
            return false;
        }
        backend.read_physical_dword(mchbar_base + MMIO_PL1_OFFSET) == Some(orig1)
            && backend.read_physical_dword(mchbar_base + MMIO_PL2_OFFSET) == Some(orig2)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn execute_combined_transaction(
        backend: &dyn CpuDriverBackend,
        mchbar_base: u64,
        pl1_watts: i32,
        pl2_watts: i32,
        pl2_enable: bool,
        tau_seconds: f64,
        static_pl1_floor_watts: Option<i32>,
        static_pl2_floor_watts: Option<i32>,
        restore_msr_to_static_floor: bool,
    ) -> CombinedTransactionResult {
        if !backend.is_initialized() {
            return CombinedTransactionResult {
                success: false,
                msr_updated: false,
                mmio_updated: false,
                rollback_attempted: false,
                rollback_succeeded: true,
                status: "CPU driver is not ready.".to_string(),
            };
        }
        if pl1_watts <= 0 || pl2_watts <= 0 || !tau_seconds.is_finite() || tau_seconds < 0.0 {
            return CombinedTransactionResult {
                success: false,
                msr_updated: false,
                mmio_updated: false,
                rollback_attempted: false,
                rollback_succeeded: true,
                status: format!(
                    "CPU limits are invalid (PL1={pl1_watts}W, PL2={pl2_watts}W, Tau={tau_seconds}s)."
                ),
            };
        }
        let pl1_mw_u64 = (pl1_watts as u64).saturating_mul(1000);
        let pl2_mw_u64 = (pl2_watts as u64).saturating_mul(1000);
        if pl1_mw_u64 > MMIO_MAX_MW as u64 || pl2_mw_u64 > MMIO_MAX_MW as u64 {
            return CombinedTransactionResult {
                success: false,
                msr_updated: false,
                mmio_updated: false,
                rollback_attempted: false,
                rollback_succeeded: true,
                status: format!("CPU limits are too high (PL1={pl1_watts}W, PL2={pl2_watts}W)."),
            };
        }

        let below_floor = matches!(
            (static_pl1_floor_watts, static_pl2_floor_watts),
            (Some(f1), Some(f2)) if pl1_watts <= f1 && pl2_watts <= f2
        );

        let (Some(units), Some(orig_msr)) = (
            backend.read_msr(MSR_RAPL_POWER_UNIT),
            backend.read_msr(MSR_PKG_POWER_LIMIT),
        ) else {
            return CombinedTransactionResult {
                success: false,
                msr_updated: false,
                mmio_updated: false,
                rollback_attempted: false,
                rollback_succeeded: true,
                status: "Could not read CPU power limits.".to_string(),
            };
        };

        let power_unit = 2.0_f64.powi(-((units & 0xF) as i32));
        let restore_msr = below_floor
            && restore_msr_to_static_floor
            && matches!(
                (static_pl1_floor_watts, static_pl2_floor_watts),
                (Some(f1), Some(f2)) if {
                    let c1 = ((orig_msr & MSR_610_PL1_POWER_MASK) as f64 * power_unit).round_ties_even() as i32;
                    let c2 = (((orig_msr & MSR_610_PL2_POWER_MASK) >> 32) as f64 * power_unit).round_ties_even() as i32;
                    c1 > f1 || c2 > f2
                }
            );
        let skip_msr = below_floor && !restore_msr;
        let msr_pl1 = if restore_msr {
            static_pl1_floor_watts.unwrap()
        } else {
            static_pl1_floor_watts.map_or(pl1_watts, |f| pl1_watts.max(f))
        };
        let msr_pl2 = if restore_msr {
            static_pl2_floor_watts.unwrap()
        } else {
            static_pl2_floor_watts.map_or(pl2_watts, |f| pl2_watts.max(f))
        };

        if !skip_msr && (orig_msr & MSR_610_LOCK_BIT) != 0 {
            return CombinedTransactionResult {
                success: false,
                msr_updated: false,
                mmio_updated: false,
                rollback_attempted: false,
                rollback_succeeded: true,
                status: "CPU power limits are locked in BIOS.".to_string(),
            };
        }

        let mmio_requested = mchbar_base != 0;
        if skip_msr && !mmio_requested {
            return CombinedTransactionResult {
                success: false,
                msr_updated: false,
                mmio_updated: false,
                rollback_attempted: false,
                rollback_succeeded: true,
                status: "Could not find CPU power registers.".to_string(),
            };
        }

        let (mut orig1, mut orig2) = (0u32, 0u32);
        if mmio_requested {
            let (Some(r1), Some(r2)) = (
                backend.read_physical_dword(mchbar_base + MMIO_PL1_OFFSET),
                backend.read_physical_dword(mchbar_base + MMIO_PL2_OFFSET),
            ) else {
                return CombinedTransactionResult {
                    success: false,
                    msr_updated: false,
                    mmio_updated: false,
                    rollback_attempted: false,
                    rollback_succeeded: true,
                    status: "Could not read CPU power registers.".to_string(),
                };
            };
            if (r2 & MMIO_PL_LOCK_BIT) != 0 {
                return CombinedTransactionResult {
                    success: false,
                    msr_updated: false,
                    mmio_updated: false,
                    rollback_attempted: false,
                    rollback_succeeded: true,
                    status: "CPU power limits are locked in hardware.".to_string(),
                };
            }
            orig1 = r1;
            orig2 = r2;
        }

        let tau_encoded = Self::encode_tau(tau_seconds, units);

        if !skip_msr {
            let pl1_raw = (msr_pl1 as f64 / power_unit).round_ties_even() as i64;
            let pl2_raw = (msr_pl2 as f64 / power_unit).round_ties_even() as i64;
            if pl1_raw < 0
                || pl1_raw > MAX_15BIT_RAW_LIMIT as i64
                || pl2_raw < 0
                || pl2_raw > MAX_15BIT_RAW_LIMIT as i64
            {
                return CombinedTransactionResult {
                    success: false,
                    msr_updated: false,
                    mmio_updated: false,
                    rollback_attempted: false,
                    rollback_succeeded: true,
                    status: format!("CPU limits are too high (PL1={msr_pl1}W, PL2={msr_pl2}W)."),
                };
            }
            let mut target = orig_msr & !MSR_610_WRITABLE_MASK;
            let c1 = orig_msr & MSR_610_PL1_CLAMP_BIT;
            let c2 = orig_msr & MSR_610_PL2_CLAMP_BIT;
            target |= ((pl1_raw as u64) & MSR_610_PL1_POWER_MASK)
                | MSR_610_PL1_ENABLE_BIT
                | c1
                | (((tau_encoded as u64) & 0x7F) << MSR_610_PL1_TIME_SHIFT);
            target |= (((pl2_raw as u64) & 0x7FFF) << MSR_610_PL2_POWER_SHIFT) | c2;
            if pl2_enable {
                target |= MSR_610_PL2_ENABLE_BIT;
            }
            let wrote = backend.write_msr(MSR_PKG_POWER_LIMIT, target);
            let matched = wrote
                && backend.read_msr(MSR_PKG_POWER_LIMIT).is_some_and(|rb| {
                    (rb & MSR_610_WRITABLE_MASK) == (target & MSR_610_WRITABLE_MASK)
                });
            if !matched {
                let rb_ok = Self::rollback_msr_verified(backend, orig_msr);
                return CombinedTransactionResult {
                    success: false,
                    msr_updated: false,
                    mmio_updated: false,
                    rollback_attempted: true,
                    rollback_succeeded: rb_ok,
                    status: if rb_ok {
                        "CPU power limits did not stick. Previous values were restored.".to_string()
                    } else {
                        "CPU power limits did not stick, and previous values were not restored."
                            .to_string()
                    },
                };
            }
        }

        if mmio_requested {
            let pl1_raw = (pl1_mw_u64 as u32) / MMIO_STEP_MW;
            let pl2_raw = (pl2_mw_u64 as u32) / MMIO_STEP_MW;
            let mut new1 = orig1 & !(MMIO_POWER_MASK | MMIO_ENABLE_BIT | MMIO_TIME_MASK);
            new1 |= (pl1_raw & MMIO_POWER_MASK) | MMIO_ENABLE_BIT;
            if tau_encoded != 0 {
                new1 |= ((tau_encoded as u32) & 0x7F) << MMIO_TIME_SHIFT;
            } else {
                new1 |= orig1 & MMIO_TIME_MASK;
            }
            let mut new2 = orig2 & !(MMIO_POWER_MASK | MMIO_ENABLE_BIT);
            new2 |= pl2_raw & MMIO_POWER_MASK;
            if pl2_enable {
                new2 |= MMIO_ENABLE_BIT;
            }

            let wrote = backend.write_physical_dword(mchbar_base + MMIO_PL1_OFFSET, new1)
                && backend.write_physical_dword(mchbar_base + MMIO_PL2_OFFSET, new2);
            let verified = wrote
                && match (
                    backend.read_physical_dword(mchbar_base + MMIO_PL1_OFFSET),
                    backend.read_physical_dword(mchbar_base + MMIO_PL2_OFFSET),
                ) {
                    (Some(v1), Some(v2)) => {
                        let m1 = (v1 & MMIO_POWER_MASK) == pl1_raw
                            && (v1 & MMIO_ENABLE_BIT) != 0
                            && (tau_encoded == 0
                                || ((v1 & MMIO_TIME_MASK) >> MMIO_TIME_SHIFT)
                                    == (tau_encoded as u32 & 0x7F));
                        let m2 = (v2 & MMIO_POWER_MASK) == pl2_raw
                            && ((v2 & MMIO_ENABLE_BIT) != 0) == pl2_enable;
                        m1 && m2
                    }
                    _ => false,
                };
            if !verified {
                let mmio_rb = Self::rollback_mmio_verified(backend, mchbar_base, orig1, orig2);
                let msr_rb = skip_msr || Self::rollback_msr_verified(backend, orig_msr);
                return CombinedTransactionResult {
                    success: false,
                    msr_updated: false,
                    mmio_updated: false,
                    rollback_attempted: true,
                    rollback_succeeded: mmio_rb && msr_rb,
                    status: if mmio_rb && msr_rb {
                        "Could not apply CPU power limits. Previous values were restored."
                            .to_string()
                    } else {
                        "Could not apply CPU power limits and rollback was incomplete.".to_string()
                    },
                };
            }
        }

        CombinedTransactionResult {
            success: true,
            msr_updated: !skip_msr,
            mmio_updated: mmio_requested,
            rollback_attempted: false,
            rollback_succeeded: true,
            status: format!(
                "CPU power limits set: PL1={pl1_watts}W, PL2={pl2_watts}W, Tau={tau_seconds}s."
            ),
        }
    }
}

/// Captured factory performance-mode baseline produced by [`DriverFactoryCalibration`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactoryModeBaseline {
    pub mode_name: &'static str,
    pub mode_byte: u8,
    pub cpu_boost: Option<bool>,
    pub cpu_pl1_watts: i32,
    pub cpu_pl2_watts: i32,
    pub tau_seconds: i32,
    pub gpu_watts: Option<i32>,
}

/// Result of [`DriverFactoryCalibration::capture`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactoryCalibrationResult {
    pub static_cpu_pl1_watts: i32,
    pub static_cpu_pl2_watts: i32,
    pub captured_gpu_profiles: bool,
    pub modes: Vec<FactoryModeBaseline>,
}

/// Read-only factory baseline capture from ERM4 or live WMI modes.
#[derive(Debug, Default)]
pub struct DriverFactoryCalibration;

impl DriverFactoryCalibration {
    const MODE_LIST: &[(&'static str, u8)] = &[
        ("Eco", 6),
        ("Quiet", 0),
        ("Balanced", 1),
        ("Performance", 4),
        ("Turbo", 5),
    ];

    fn snap_5(watts: u8, max_watts: i32) -> i32 {
        let clamped = (watts as i32).clamp(0, max_watts);
        ((clamped as f64 / 5.0).round_ties_even() as i32) * 5
    }

    pub fn capture(
        backend: &dyn CpuDriverBackend,
        memory: &dyn PhysicalMemoryByteAccess,
        acpi: &dyn AcpiTableProvider,
        erm4: &mut AcerErm4Table,
        gpu_baseline_watts: Option<i32>,
        modes: Option<&mut dyn AcerPowerModeController>,
        settle: &dyn Fn(),
    ) -> Result<FactoryCalibrationResult, String> {
        if !backend.is_initialized() {
            return Err("CPU driver is not ready.".to_string());
        }
        let static_limits = CpuPowerLimitController::read_msr_power_limits(backend);
        if !static_limits.success || static_limits.pl1_watts < 5 || static_limits.pl2_watts < 5 {
            return Err("Could not read factory CPU power limits.".to_string());
        }
        let cpu_boost = backend
            .read_msr(MSR_IA32_MISC_ENABLE)
            .map(|misc| (misc & (1 << 38)) == 0);

        if let Some(base) = erm4.try_resolve(memory, acpi)
            && AcerErm4Table::has_predator_signature(memory, base)
        {
            let mut captured = Vec::with_capacity(Self::MODE_LIST.len());
            for &(name, mode) in Self::MODE_LIST {
                let addr = base + AcerErm4Table::mode_db_offset(mode).unwrap();
                let mut record = [0u8; 7];
                for (i, slot) in record.iter_mut().enumerate() {
                    *slot = memory
                        .read_physical_byte(addr - 4 + i as u64)
                        .ok_or_else(|| format!("Could not read factory defaults for {name}."))?;
                }
                for (i, &expected) in record.iter().enumerate() {
                    if memory.read_physical_byte(addr - 4 + i as u64) != Some(expected) {
                        return Err(format!("{name} changed while reading; try again."));
                    }
                }
                if record[1] < 5 || record[3] < 5 || record.iter().all(|&v| v == u8::MAX) {
                    return Err(format!(
                        "Could not qualify the ERM4 CPU power limits for {name}."
                    ));
                }
                let gpu_delta = Self::snap_5(record[5], 255);
                let gpu_db = Self::snap_5(record[4], 25);
                captured.push(FactoryModeBaseline {
                    mode_name: name,
                    mode_byte: mode,
                    cpu_boost,
                    cpu_pl1_watts: record[1] as i32,
                    cpu_pl2_watts: record[3] as i32,
                    tau_seconds: record[2] as i32,
                    gpu_watts: gpu_baseline_watts.map(|b| b + gpu_delta + gpu_db),
                });
            }
            return Ok(FactoryCalibrationResult {
                static_cpu_pl1_watts: static_limits.pl1_watts,
                static_cpu_pl2_watts: static_limits.pl2_watts,
                captured_gpu_profiles: true,
                modes: captured,
            });
        }

        let Some(ctrl) = modes else {
            return Err(
                "Could not read factory power limits. Acer mode switching is unavailable."
                    .to_string(),
            );
        };
        let live_modes: Vec<(&'static str, u8)> = Self::MODE_LIST
            .iter()
            .copied()
            .filter(|&(_, m)| m != 6 || ctrl.supports_acer_power_mode(6))
            .collect();
        if live_modes
            .iter()
            .any(|&(_, m)| !ctrl.supports_acer_power_mode(m))
        {
            return Err(
                "Firmware did not confirm all required factory performance modes.".to_string(),
            );
        }
        if live_modes
            .iter()
            .any(|&(_, m)| !ctrl.can_select_acer_power_mode(m))
        {
            return Err(
                "Connect AC power before capturing live factory performance modes.".to_string(),
            );
        }
        let mchbar = backend
            .try_read_mchbar()
            .filter(|&a| a != 0)
            .ok_or_else(|| "Could not find CPU power registers.".to_string())?;
        let original_mode = ctrl
            .try_get_acer_power_mode()
            .filter(|&m| live_modes.iter().any(|&(_, lm)| lm == m))
            .ok_or_else(|| "Could not read the current Acer mode.".to_string())?;
        let units = backend
            .read_msr(MSR_RAPL_POWER_UNIT)
            .ok_or_else(|| "Could not read CPU power units.".to_string())?;

        let mut captured = Vec::with_capacity(live_modes.len());
        let mut capture_err: Option<String> = None;
        for &(name, mode) in &live_modes {
            if !ctrl.set_acer_power_mode(mode) {
                capture_err = Some(format!("Could not switch to {name} for capture."));
                break;
            }
            settle();
            if ctrl.try_get_acer_power_mode() != Some(mode) {
                capture_err = Some(format!("{name} did not stick after switching; try again."));
                break;
            }
            let mmio = CpuPowerLimitController::read_mmio_power_limits(backend, mchbar);
            if !mmio.success {
                capture_err = Some(format!("Could not read CPU limits for {name}."));
                break;
            }
            let pl1 = (mmio.pl1_mw / 1000) as i32;
            let pl2 = (mmio.pl2_mw / 1000) as i32;
            if pl1 < 5 || pl2 < 5 {
                capture_err = Some(format!(
                    "{name} CPU limits are invalid (PL1={pl1}W, PL2={pl2}W)."
                ));
                break;
            }
            let tau = CpuPowerLimitController::decode_tau(mmio.pl1_tau_raw, units).round_ties_even()
                as i32;
            captured.push(FactoryModeBaseline {
                mode_name: name,
                mode_byte: mode,
                cpu_boost,
                cpu_pl1_watts: pl1,
                cpu_pl2_watts: pl2,
                tau_seconds: snap_tau_selection(tau.clamp(0, INFINITE_TAU_SLIDER_VALUE)),
                gpu_watts: None,
            });
        }

        let restored = ctrl.set_acer_power_mode(original_mode);
        if restored {
            settle();
        }
        let restore_verified = restored && ctrl.try_get_acer_power_mode() == Some(original_mode);
        if !restore_verified {
            let suffix = capture_err.map(|e| format!(" ({e})")).unwrap_or_default();
            return Err(format!(
                "Could not restore the original Acer mode after capture.{suffix}"
            ));
        }
        if let Some(err) = capture_err {
            return Err(err);
        }

        Ok(FactoryCalibrationResult {
            static_cpu_pl1_watts: static_limits.pl1_watts,
            static_cpu_pl2_watts: static_limits.pl2_watts,
            captured_gpu_profiles: false,
            modes: captured,
        })
    }
}

/// Verified thermal-limit baseline persisted before first TCC offset write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuThermalLimitBaseline {
    pub hardware_key: String,
    pub tj_max_celsius: i32,
    pub offset_celsius: i32,
}

/// Planned per-core OC mailbox ratio change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreRatioTarget {
    pub logical_processor: usize,
    pub apic_id: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreRatioChange {
    pub target: CoreRatioTarget,
    pub before: u32,
    pub after: u32,
}

/// Pure planning and transactional rollback helper for Intel OC mailbox (`0x150`) P-core ratios.
#[derive(Debug, Default)]
pub struct CpuAdvancedTuning;

impl CpuAdvancedTuning {
    pub const MAILBOX_MSR: u32 = 0x150;
    pub const MAILBOX_BUSY: u64 = 1 << 63;
    pub const CMD_READ_RATIO: u8 = 0x1C;
    pub const CMD_WRITE_RATIO: u8 = 0x1D;
    pub const QUALIFIED_APIC_IDS: &[u32] = &[0, 8, 32, 40, 48, 56, 80, 88];

    pub fn plan_ratio(
        plan: &mut Vec<CoreRatioChange>,
        target: CoreRatioTarget,
        requested_ratio: i32,
        minimum_ratio: i32,
        current_value: u32,
    ) -> Result<(), String> {
        let current_ratio = (current_value & 0xFF) as i32;
        let fused_ratio = ((current_value >> 8) & 0xFF) as i32;
        if fused_ratio < current_ratio || current_ratio < minimum_ratio {
            return Err(format!(
                "APIC {} ratio capability could not be verified.",
                target.apic_id
            ));
        }
        if requested_ratio < minimum_ratio || requested_ratio > fused_ratio {
            return Err(format!(
                "APIC {} maximum ratio is outside its hardware limits.",
                target.apic_id
            ));
        }
        if requested_ratio != current_ratio {
            plan.push(CoreRatioChange {
                target,
                before: current_value,
                after: (current_value & !0xFF) | (requested_ratio as u32),
            });
        }
        Ok(())
    }

    pub fn apply_plan(
        plan: &[CoreRatioChange],
        mut apply: impl FnMut(CoreRatioChange) -> Result<(), String>,
    ) -> Result<(), String> {
        for (idx, &change) in plan.iter().enumerate() {
            if let Err(primary) = apply(change) {
                let mut errors = vec![primary.clone()];
                for rev in (0..=idx).rev() {
                    let c = plan[rev];
                    let rollback = CoreRatioChange {
                        target: c.target,
                        before: c.after,
                        after: c.before,
                    };
                    if let Err(rb_err) = apply(rollback) {
                        errors.push(rb_err);
                    }
                }
                if errors.len() > 1 {
                    return Err(format!(
                        "Advanced CPU tuning failed and rollback could not be verified: {}",
                        errors.join("; ")
                    ));
                }
                return Err(primary);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use preysense_contracts::clock::FakeClock;

    struct FakeCpuBackend {
        initialized: bool,
        msrs: std::cell::RefCell<HashMap<u32, u64>>,
        dwords: std::cell::RefCell<HashMap<u64, u32>>,
        bytes: HashMap<u64, u8>,
        write_msr_count: std::cell::Cell<usize>,
        fail_first_msr_write_after_mut: bool,
    }

    impl FakeCpuBackend {
        fn new() -> Self {
            Self {
                initialized: true,
                msrs: std::cell::RefCell::new(HashMap::new()),
                dwords: std::cell::RefCell::new(HashMap::new()),
                bytes: HashMap::new(),
                write_msr_count: std::cell::Cell::new(0),
                fail_first_msr_write_after_mut: false,
            }
        }
    }

    impl CpuDriverBackend for FakeCpuBackend {
        fn is_initialized(&self) -> bool {
            self.initialized
        }
        fn read_msr(&self, msr: u32) -> Option<u64> {
            self.msrs.borrow().get(&msr).copied()
        }
        fn write_msr(&self, msr: u32, value: u64) -> bool {
            let n = self.write_msr_count.get() + 1;
            self.write_msr_count.set(n);
            self.msrs.borrow_mut().insert(msr, value);
            !(self.fail_first_msr_write_after_mut && n == 1)
        }
        fn read_physical_dword(&self, addr: u64) -> Option<u32> {
            self.dwords.borrow().get(&addr).copied()
        }
        fn write_physical_dword(&self, addr: u64, value: u32) -> bool {
            self.dwords.borrow_mut().insert(addr, value);
            true
        }
        fn try_read_mchbar(&self) -> Option<u64> {
            Some(0xFED1_0000)
        }
    }

    impl PhysicalMemoryByteAccess for FakeCpuBackend {
        fn read_physical_byte(&self, addr: u64) -> Option<u8> {
            self.bytes.get(&addr).copied()
        }
        fn write_physical_byte(&self, _addr: u64, _val: u8) -> bool {
            false
        }
    }

    fn make_units(power_exp: u64, time_exp: u64) -> u64 {
        ((time_exp & 0xF) << 16) | (power_exp & 0xF)
    }

    #[test]
    fn prochot_decode_sanity_and_lock_bit_exclusion() {
        let raw = (105u64 << 16) | (8u64 << 24);
        let snap = CpuProchotReadback::try_decode(raw, IntelTccTempMasks::TIGER_LAKE).unwrap();
        assert_eq!(snap.tj_max_celsius, 105);
        assert_eq!(snap.offset_celsius, 8);
        assert_eq!(snap.activation_temperature_celsius(), 97);
        assert!(!snap.locked);
        assert_eq!(
            IntelCpuTemperature::resolve_immediate_raw_temp_c(
                Some(snap.activation_temperature_celsius()),
                DEFAULT_IMMEDIATE_RAW_TEMP_C
            ),
            92
        );

        let locked = (105u64 << 16) | (8u64 << 24) | TEMPERATURE_TARGET_LOCK_BIT;
        let lsnap = CpuProchotReadback::try_decode(locked, IntelTccTempMasks::DEFAULT).unwrap();
        assert!(lsnap.locked);
        assert_eq!(lsnap.offset_celsius, 8);
        assert_eq!(lsnap.activation_temperature_celsius(), 97);

        // Out-of-bounds (< 50 C) rejected.
        let invalid = (60u64 << 16) | (0x3Fu64 << 24);
        assert_eq!(
            CpuProchotReadback::try_decode(invalid, IntelTccTempMasks::TIGER_LAKE),
            None
        );

        // Nehalem has 0 TCC offset width.
        let nehalem = (100u64 << 16) | (0x3Fu64 << 24);
        let nsnap = CpuProchotReadback::try_decode(nehalem, IntelTccTempMasks::NEHALEM).unwrap();
        assert_eq!(nsnap.offset_celsius, 0);
        assert_eq!(nsnap.activation_temperature_celsius(), 100);
    }

    #[test]
    fn external_prochot_bit2_is_excluded_from_smoothing_bypass() {
        assert!(!CpuTelemetryReader::has_active_thermal_status(Some(
            THERM_STATUS_PROCHOT_BIT
        )));
        assert!(!CpuTelemetryReader::has_active_thermal_status(Some(
            THERM_STATUS_POWER_LIMIT_BIT | THERM_STATUS_PROCHOT_BIT
        )));
        assert!(CpuTelemetryReader::has_active_thermal_status(Some(
            THERM_STATUS_THERMAL_BIT
        )));
        assert!(CpuTelemetryReader::has_active_thermal_status(Some(
            THERM_STATUS_CRITICAL_BIT
        )));
        // Diagnostic reporting still includes bit 2.
        assert_eq!(
            CpuTelemetryReader::decode_package_throttle_reasons(THERM_STATUS_PROCHOT_BIT),
            THERM_STATUS_PROCHOT_BIT
        );
    }

    #[test]
    fn rapl_power_rollover_and_combined_transaction_rollback() {
        let clock = Arc::new(FakeClock::new(0, 0));
        let backend = FakeCpuBackend::new();
        backend
            .msrs
            .borrow_mut()
            .insert(MSR_RAPL_POWER_UNIT, make_units(3, 10));
        // Energy unit = 1/1024 J -> start near u32::MAX to test wrap-around.
        backend
            .msrs
            .borrow_mut()
            .insert(MSR_RAPL_POWER_UNIT, (10 << 8) | make_units(3, 10));
        backend
            .msrs
            .borrow_mut()
            .insert(MSR_PKG_ENERGY_STATUS, u32::MAX as u64 - 10_000);

        let reader = CpuTelemetryReader::new(clock.clone(), IntelTccTempMasks::DEFAULT, true);
        assert_eq!(reader.read_package_power_watts(&backend), None); // priming sample
        clock.advance_ms(1_000);
        // Delta = 10_001 + 40_200 = 50_201 ticks -> ~49.0 W.
        backend
            .msrs
            .borrow_mut()
            .insert(MSR_PKG_ENERGY_STATUS, 40_200);
        let watts = reader.read_package_power_watts(&backend).unwrap();
        assert!((watts - 49.0).abs() < 0.2);

        // Failed MSR write that mutated hardware triggers verified rollback.
        let mut rb_backend = FakeCpuBackend::new();
        rb_backend.fail_first_msr_write_after_mut = true;
        rb_backend
            .msrs
            .borrow_mut()
            .insert(MSR_RAPL_POWER_UNIT, make_units(3, 10));
        const ORIG: u64 = 0x0000_8208_0000_8168;
        rb_backend
            .msrs
            .borrow_mut()
            .insert(MSR_PKG_POWER_LIMIT, ORIG);
        let res = CpuPowerLimitController::execute_combined_transaction(
            &rb_backend,
            0,
            45,
            65,
            true,
            28.0,
            None,
            None,
            false,
        );
        assert!(!res.success);
        assert!(res.rollback_attempted);
        assert!(res.rollback_succeeded);
        assert_eq!(rb_backend.read_msr(MSR_PKG_POWER_LIMIT), Some(ORIG));
    }

    #[test]
    fn turbo_limits_and_tau_encode_decode() {
        let backend = FakeCpuBackend::new();
        backend.msrs.borrow_mut().insert(MSR_TURBO_RATIO_LIMIT, 54);
        backend
            .msrs
            .borrow_mut()
            .insert(MSR_SECONDARY_TURBO_RATIO_LIMIT, 46);
        backend
            .msrs
            .borrow_mut()
            .insert(MSR_PLATFORM_INFO, 27u64 << 8);
        let limits = CpuTurboFrequencyLimits::read_for_family_model(&backend, 6, 0xC6, true);
        assert_eq!(limits.performance_mhz, Some(5400));
        assert_eq!(limits.efficiency_mhz, Some(4600));
        assert_eq!(limits.performance_base_mhz, Some(2700));

        let units = make_units(3, 10);
        assert_eq!(CpuPowerLimitController::encode_tau(0.0, units), 0x01);
        assert_eq!(
            CpuPowerLimitController::encode_tau(INFINITE_TAU_SLIDER_VALUE as f64, units),
            INFINITE_TAU_ENCODED_VALUE
        );
        let enc56 = CpuPowerLimitController::encode_tau(56.0, units);
        assert!((CpuPowerLimitController::decode_tau(enc56, units) - 56.0).abs() < 0.01);
    }

    #[test]
    fn advanced_tuning_apply_plan_rolls_back_on_error() {
        let mut plan = Vec::new();
        let t0 = CoreRatioTarget {
            logical_processor: 0,
            apic_id: 0,
        };
        let t1 = CoreRatioTarget {
            logical_processor: 1,
            apic_id: 8,
        };
        CpuAdvancedTuning::plan_ratio(&mut plan, t0, 50, 8, (54 << 8) | 52).unwrap();
        CpuAdvancedTuning::plan_ratio(&mut plan, t1, 48, 8, (54 << 8) | 52).unwrap();
        assert_eq!(plan.len(), 2);

        let mut applied = Vec::new();
        let mut call = 0usize;
        let err = CpuAdvancedTuning::apply_plan(&plan, |c| {
            call += 1;
            applied.push((c.target.apic_id, c.before, c.after));
            if call == 2 {
                Err("simulated readback mismatch".to_string())
            } else {
                Ok(())
            }
        });
        assert!(err.is_err());
        assert_eq!(applied.len(), 4); // apply t0, fail t1, rollback t1, rollback t0.
        assert_eq!(applied[2], (8, (54 << 8) | 48, (54 << 8) | 52));
        assert_eq!(applied[3], (0, (54 << 8) | 50, (54 << 8) | 52));
    }
}
