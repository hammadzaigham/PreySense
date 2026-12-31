//! CPU MSR telemetry, TCC/PROCHOT masks & readback, turbo frequency limits,
//! RAPL/PL1/PL2 MSR+MMIO transactions, factory calibration, advanced OC mailbox
//! planning, and RAII thread affinity scopes.
//!
//! Ported from `IntelTccTempMasks.cs`, `CpuProchotReadback.cs`, `CpuTelemetryReader.cs`,
//! `CpuThermalLimitController.cs`, `CpuTurboFrequencyLimits.cs`, `CpuPowerLimitController.cs`,
//! `CpuAdvancedTuning.cs`, `ThreadAffinityScope.cs`, `DriverFactoryCalibration.cs`,
//! `IntelCpuTemperature.cs`, and `IntelCpuVoltage.cs`.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use preysense_contracts::clock::Clock;
use preysense_platform::windows::Win32::Foundation::{
    CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use preysense_platform::windows::Win32::System::SystemInformation::{
    GROUP_AFFINITY, GetLogicalProcessorInformationEx, RelationProcessorPackage,
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use preysense_platform::windows::Win32::System::Threading::{
    ALL_PROCESSOR_GROUPS, CreateMutexExW, GetActiveProcessorCount, GetCurrentThread,
    MUTEX_MODIFY_STATE, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE, SetThreadAffinityMask,
    SetThreadGroupAffinity, WaitForSingleObject,
};
use preysense_platform::windows_core::w;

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
pub const TAU_SLIDER_STEPS: &[i32] = &[
    0,
    1,
    2,
    4,
    8,
    16,
    32,
    64,
    128,
    256,
    INFINITE_TAU_SLIDER_VALUE,
];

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
    /// Minimum user-selectable PROCHOT activation target (°C), matching
    /// `CpuThermalLimitController.MinimumTargetCelsius`.
    pub const MINIMUM_TARGET_CELSIUS: i32 = 60;

    pub const fn activation_temperature_celsius(self) -> i32 {
        self.tj_max_celsius - self.offset_celsius
    }

    /// Computes the shared PROCHOT target floor `(tj_max_celsius - tcc_offset_mask).max(60)`.
    pub const fn minimum_target_celsius(self) -> i32 {
        let floor = self.tj_max_celsius - self.tcc_offset_mask as i32;
        if floor > Self::MINIMUM_TARGET_CELSIUS {
            floor
        } else {
            Self::MINIMUM_TARGET_CELSIUS
        }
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

fn p_or_e_max(slot: &mut i32, value: i32) {
    if value > *slot {
        *slot = value;
    }
}

fn current_processor_is_efficiency_core() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        let max_leaf = core::arch::x86_64::__cpuid(0).eax;
        if max_leaf >= 0x1A {
            let leaf7 = core::arch::x86_64::__cpuid_count(0x07, 0);
            if (leaf7.edx & (1 << 15)) != 0 {
                let core_type = (core::arch::x86_64::__cpuid_count(0x1A, 0).eax >> 24) as u8;
                return core_type == 0x20;
            }
        }
    }
    false
}

/// Logical processor count used by topology clock sampling.
pub fn active_logical_processor_count() -> usize {
    // SAFETY: Queries the active logical processor count across all groups.
    let count = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) } as usize;
    count.max(1)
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

#[derive(Debug, Default, Clone, Copy)]
struct ProcessorFrequencyState {
    last_aperf: u64,
    last_mperf: u64,
    last_tsc: u64,
    last_timestamp_ns: Option<u64>,
}

/// Authoritative CPU telemetry reader using MSR backends with rollover-safe RAPL deltas.
pub struct CpuTelemetryReader {
    clock: Arc<dyn Clock>,
    masks: IntelTccTempMasks,
    has_known_tcc_offset_width: bool,
    rapl: Mutex<RaplEnergyState>,
    cached_target: Mutex<Option<(u64, u64, u64)>>, // (raw, timestamp_ns, generation)
    target_generation: Mutex<u64>,
    reference_clock_mhz: Mutex<Option<f64>>,
    per_processor: Mutex<Vec<ProcessorFrequencyState>>,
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
            reference_clock_mhz: Mutex::new(None),
            per_processor: Mutex::new(Vec::new()),
        }
    }

    /// Overrides the discovered invariant reference clock. Production discovery still
    /// prefers CPUID leaf `0x16`, then `MSR_PLATFORM_INFO` bits `[15:8] * 100`.
    pub fn set_reference_clock_mhz(&self, mhz: f64) {
        if mhz > 0.0
            && let Ok(mut slot) = self.reference_clock_mhz.lock()
        {
            *slot = Some(mhz);
        }
    }

    pub fn reset_frequency_baselines(&self) {
        if let Ok(mut cores) = self.per_processor.lock() {
            cores.clear();
        }
    }

    /// Discovers the invariant reference clock in MHz without assuming a 2700 MHz default.
    pub fn discover_reference_clock_mhz(backend: Option<&dyn CpuDriverBackend>) -> Option<f64> {
        #[cfg(target_arch = "x86_64")]
        {
            let max_leaf = core::arch::x86_64::__cpuid(0).eax;
            if max_leaf >= 0x16 {
                let freq = core::arch::x86_64::__cpuid(0x16);
                let base_mhz = (freq.eax & 0xFFFF) as i32;
                if base_mhz > 100 && base_mhz < 10_000 {
                    return Some(f64::from(base_mhz));
                }
            }
        }
        let backend = backend?;
        if !backend.is_initialized() {
            return None;
        }
        let platform_info = backend.read_msr(MSR_PLATFORM_INFO)?;
        let max_non_turbo_ratio = ((platform_info >> 8) & 0xFF) as i32;
        (max_non_turbo_ratio > 0 && max_non_turbo_ratio <= 100)
            .then_some(f64::from(max_non_turbo_ratio) * 100.0)
    }

    fn reference_clock_mhz(&self, backend: &dyn CpuDriverBackend) -> Option<f64> {
        let mut slot = self.reference_clock_mhz.lock().ok()?;
        if slot.is_none() {
            *slot = Self::discover_reference_clock_mhz(Some(backend));
        }
        slot.filter(|mhz| *mhz > 0.0)
    }

    /// Qualified Arrow Lake VID from `IA32_PERF_STATUS[47:32]`, scaled by 1/8192 V.
    pub fn read_core_voltage_vid(
        &self,
        backend: &dyn CpuDriverBackend,
        family_model: Option<(i32, i32)>,
    ) -> Option<f32> {
        if !backend.is_initialized() {
            return None;
        }
        let (family, model) =
            family_model.or_else(IntelTccTempMasks::try_get_intel_family_model)?;
        if !IntelCpuVoltage::is_supported_model(family, model) {
            return None;
        }
        let raw = backend.read_msr(MSR_IA32_PERF_STATUS)?;
        IntelCpuVoltage::decode_perf_status(raw)
    }

    /// Samples every logical processor with affinity pinning and returns
    /// `(PActive, EActive, PEffective, EEffective)` maxima, matching C# topology clocks.
    pub fn sample_topology_clocks(
        &self,
        backend: &dyn CpuDriverBackend,
        include_effective: bool,
        logical_count: usize,
    ) -> (Option<i32>, Option<i32>, Option<i32>, Option<i32>) {
        if !backend.is_initialized() || logical_count == 0 {
            return (None, None, None, None);
        }
        let Some(ref_clock) = self.reference_clock_mhz(backend) else {
            return (None, None, None, None);
        };

        let mut p_active = 0i32;
        let mut e_active = 0i32;
        let mut p_effective = 0i32;
        let mut e_effective = 0i32;
        let mut has_p = false;
        let mut has_e = false;

        let Ok(mut cores) = self.per_processor.lock() else {
            return (None, None, None, None);
        };
        if cores.len() < logical_count {
            cores.resize(logical_count, ProcessorFrequencyState::default());
        }
        for core in 0..logical_count {
            let Some((sample, is_e)) =
                self.sample_frequency_core(backend, core, include_effective, ref_clock, &mut cores)
            else {
                continue;
            };
            if is_e {
                has_e = true;
                p_or_e_max(&mut e_active, sample.active_frequency_mhz as i32);
                if include_effective {
                    p_or_e_max(&mut e_effective, sample.effective_frequency_mhz as i32);
                }
            } else {
                has_p = true;
                p_or_e_max(&mut p_active, sample.active_frequency_mhz as i32);
                if include_effective {
                    p_or_e_max(&mut p_effective, sample.effective_frequency_mhz as i32);
                }
            }
        }
        drop(cores);

        (
            has_p.then_some(p_active),
            has_e.then_some(e_active),
            include_effective.then_some(p_effective).filter(|_| has_p),
            include_effective.then_some(e_effective).filter(|_| has_e),
        )
    }

    fn sample_frequency_core(
        &self,
        backend: &dyn CpuDriverBackend,
        logical_processor: usize,
        include_effective: bool,
        ref_clock: f64,
        cores: &mut [ProcessorFrequencyState],
    ) -> Option<(FrequencySample, bool)> {
        let pin = ThreadAffinityScope::pin(Some(logical_processor));
        if !pin.is_pinned() {
            return None;
        }
        let is_e = current_processor_is_efficiency_core();
        let aperf = backend.read_msr(MSR_IA32_APERF)?;
        let mperf = backend.read_msr(MSR_IA32_MPERF)?;
        let tsc = if include_effective {
            backend.read_msr(MSR_IA32_TIME_STAMP_COUNTER).unwrap_or(0)
        } else {
            0
        };
        drop(pin);

        let now_ns = self.clock.monotonic_nanos();
        let state = &mut cores[logical_processor];
        let Some(prev_ns) = state.last_timestamp_ns else {
            *state = ProcessorFrequencyState {
                last_aperf: aperf,
                last_mperf: mperf,
                last_tsc: tsc,
                last_timestamp_ns: Some(now_ns),
            };
            return None;
        };
        let elapsed_sec = now_ns.saturating_sub(prev_ns) as f64 / 1_000_000_000.0;
        if elapsed_sec < 0.05 {
            return None;
        }
        if elapsed_sec > 30.0 || aperf < state.last_aperf || mperf < state.last_mperf {
            *state = ProcessorFrequencyState {
                last_aperf: aperf,
                last_mperf: mperf,
                last_tsc: tsc,
                last_timestamp_ns: Some(now_ns),
            };
            return None;
        }
        let delta_aperf = aperf - state.last_aperf;
        let delta_mperf = mperf - state.last_mperf;
        let delta_tsc = if include_effective && tsc >= state.last_tsc && state.last_tsc > 0 {
            tsc - state.last_tsc
        } else {
            0
        };
        let previous_tsc = state.last_tsc;
        *state = ProcessorFrequencyState {
            last_aperf: aperf,
            last_mperf: mperf,
            last_tsc: if include_effective { tsc } else { previous_tsc },
            last_timestamp_ns: Some(now_ns),
        };
        if !include_effective {
            let active = if delta_mperf == 0 {
                0
            } else {
                (ref_clock * (delta_aperf as f64 / delta_mperf as f64))
                    .round_ties_even()
                    .clamp(0.0, 10_000.0) as u32
            };
            return Some((
                FrequencySample {
                    active_frequency_mhz: active,
                    effective_frequency_mhz: 0,
                    active_ratio_percent: 0.0,
                },
                is_e,
            ));
        }
        if previous_tsc == 0 {
            return None;
        }
        Self::compute_frequency_sample(delta_aperf, delta_mperf, delta_tsc, elapsed_sec, ref_clock)
            .map(|sample| (sample, is_e))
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

/// Sparse CPU power-limit request; `None` fields keep their raw register bits in MSR and MMIO.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PowerLimitWriteRequest {
    pub pl1_watts: Option<i32>,
    pub pl2_watts: Option<i32>,
    pub tau_seconds: Option<f64>,
}

impl PowerLimitWriteRequest {
    pub const fn is_empty(&self) -> bool {
        self.pl1_watts.is_none() && self.pl2_watts.is_none() && self.tau_seconds.is_none()
    }
}

/// Register values a sparse power-limit write must program; `None` means the register is unchanged.
#[derive(Debug)]
pub struct MaskedPowerLimitPlan {
    orig_msr: u64,
    mmio: Option<(u32, u32)>,
    request: PowerLimitWriteRequest,
    msr: Option<u64>,
    mmio_reg1: Option<u32>,
    mmio_reg2: Option<u32>,
}

impl MaskedPowerLimitPlan {
    pub fn msr_target(&self) -> Option<u64> {
        self.msr
    }
    pub fn mmio_targets(&self) -> (Option<u32>, Option<u32>) {
        (self.mmio_reg1, self.mmio_reg2)
    }

    pub const fn is_noop(&self) -> bool {
        self.msr.is_none() && self.mmio_reg1.is_none() && self.mmio_reg2.is_none()
    }
}

const MMIO_REG1_VERIFY_MASK: u32 = MMIO_POWER_MASK | MMIO_ENABLE_BIT | MMIO_TIME_MASK;
const MMIO_REG2_VERIFY_MASK: u32 = MMIO_POWER_MASK | MMIO_ENABLE_BIT;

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
        Self::rollback_mmio_fields(backend, mchbar_base, Some(orig1), Some(orig2)) == (true, true)
    }

    /// Roll back every attempted register independently, even if another rollback fails.
    /// An omitted register was never written and needs no recovery.
    pub fn rollback_mmio_fields(
        backend: &dyn CpuDriverBackend,
        mchbar_base: u64,
        orig1: Option<u32>,
        orig2: Option<u32>,
    ) -> (bool, bool) {
        let restore = |offset, value| {
            Self::write_dword_verified(backend, mchbar_base + offset, value, u32::MAX)
        };
        (
            orig1.is_none_or(|v| restore(MMIO_PL1_OFFSET, v)),
            orig2.is_none_or(|v| restore(MMIO_PL2_OFFSET, v)),
        )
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

        let tau_encoded = if tau_seconds > 0.0 {
            Self::encode_tau(tau_seconds, units)
        } else {
            0
        };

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
            let time_bits = if tau_encoded != 0 {
                ((tau_encoded as u64) & 0x7F) << MSR_610_PL1_TIME_SHIFT
            } else {
                orig_msr & MSR_610_PL1_TIME_MASK
            };
            target |= ((pl1_raw as u64) & MSR_610_PL1_POWER_MASK)
                | MSR_610_PL1_ENABLE_BIT
                | c1
                | time_bits;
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

            let wrote_first = backend.write_physical_dword(mchbar_base + MMIO_PL1_OFFSET, new1);
            let wrote =
                wrote_first && backend.write_physical_dword(mchbar_base + MMIO_PL2_OFFSET, new2);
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
                let (reg1_rb, reg2_rb) = Self::rollback_mmio_fields(
                    backend,
                    mchbar_base,
                    Some(orig1),
                    wrote_first.then_some(orig2),
                );
                let mmio_rb = reg1_rb && reg2_rb;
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

    fn msr_power_raw(watts: i32, power_unit: f64) -> Option<u64> {
        let raw = (watts as f64 / power_unit).round_ties_even() as i64;
        (0..=MAX_15BIT_RAW_LIMIT as i64)
            .contains(&raw)
            .then_some(raw as u64)
    }

    /// Plans sparse MSR `0x610` / MMIO `0x59A0`/`0x59A4` values from raw current registers.
    ///
    /// Requested fields replace only their own power, enable, and time-window bits; unrequested
    /// fields and enable bits keep their raw values in each register. Static floors apply to the
    /// MSR only, and the MSR is left to firmware when every requested limit is at or below its
    /// floor. Tau alone is MMIO-only. Missing or invalid calibration never authorizes MSR.
    pub fn plan_masked_power_limits(
        units: u64,
        orig_msr: u64,
        mmio: Option<(u32, u32)>,
        request: PowerLimitWriteRequest,
        static_pl1_floor_watts: Option<i32>,
        static_pl2_floor_watts: Option<i32>,
    ) -> Result<MaskedPowerLimitPlan, String> {
        let max_watts = (MMIO_MAX_MW / 1000) as i32;
        for (label, watts) in [("PL1", request.pl1_watts), ("PL2", request.pl2_watts)] {
            if let Some(w) = watts
                && (w <= 0 || w > max_watts)
            {
                return Err(format!("CPU {label} limit is invalid ({w}W)."));
            }
        }
        if let Some(t) = request.tau_seconds
            && (!t.is_finite() || t < 0.0)
        {
            return Err(format!("CPU Tau is invalid ({t}s)."));
        }

        let power_unit = 2.0_f64.powi(-((units & 0xF) as i32));
        // Treat Tau <= 0 ("Off" / Default) as no override so firmware/hardware default is kept
        // rather than encoding 0x01 (~1.95 ms), matching Intel XTU, ThrottleStop, and intel_rapl.
        let effective_tau = request.tau_seconds.filter(|&t| t > 0.0);
        let tau_encoded = effective_tau.map(|t| Self::encode_tau(t, units));
        let floors = static_pl1_floor_watts
            .zip(static_pl2_floor_watts)
            .filter(|(a, b)| (5..=1000).contains(a) && (5..=1000).contains(b));
        let raised_pl1 = request
            .pl1_watts
            .filter(|&w| floors.is_some_and(|(f, _)| w > f));
        let raised_pl2 = request
            .pl2_watts
            .filter(|&w| floors.is_some_and(|(_, f)| w > f));
        if mmio.is_none()
            && (raised_pl1 != request.pl1_watts
                || raised_pl2 != request.pl2_watts
                || (effective_tau.is_some() && raised_pl1.is_none() && raised_pl2.is_none()))
        {
            return Err("MMIO is required for CPU limits at or below factory or Tau alone.".into());
        }

        let mut plan = MaskedPowerLimitPlan {
            orig_msr,
            mmio,
            request,
            msr: None,
            mmio_reg1: None,
            mmio_reg2: None,
        };
        if raised_pl1.is_some() || raised_pl2.is_some() {
            let mut target = orig_msr;
            if let Some(watts) = raised_pl1 {
                let raw = Self::msr_power_raw(watts, power_unit)
                    .ok_or_else(|| format!("CPU limits are too high (PL1={watts}W)."))?;
                target = (target & !MSR_610_PL1_POWER_MASK) | raw | MSR_610_PL1_ENABLE_BIT;
            }
            if let Some(watts) = raised_pl2 {
                let raw = Self::msr_power_raw(watts, power_unit)
                    .ok_or_else(|| format!("CPU limits are too high (PL2={watts}W)."))?;
                target = (target & !MSR_610_PL2_POWER_MASK)
                    | (raw << MSR_610_PL2_POWER_SHIFT)
                    | MSR_610_PL2_ENABLE_BIT;
            }
            if let Some(tau) = tau_encoded {
                target = (target & !MSR_610_PL1_TIME_MASK)
                    | (((tau as u64) & 0x7F) << MSR_610_PL1_TIME_SHIFT);
            }
            if (target & MSR_610_WRITABLE_MASK) != (orig_msr & MSR_610_WRITABLE_MASK) {
                plan.msr = Some(target);
            }
        }

        if let Some((orig1, orig2)) = mmio {
            let mut new1 = orig1;
            if let Some(w) = request.pl1_watts {
                let raw = (w as u32 * 1000) / MMIO_STEP_MW;
                new1 = (new1 & !MMIO_POWER_MASK) | (raw & MMIO_POWER_MASK) | MMIO_ENABLE_BIT;
            }
            if let Some(tau) = tau_encoded {
                new1 = (new1 & !MMIO_TIME_MASK) | (((tau as u32) & 0x7F) << MMIO_TIME_SHIFT);
            }
            let mut new2 = orig2;
            if let Some(w) = request.pl2_watts {
                let raw = (w as u32 * 1000) / MMIO_STEP_MW;
                new2 = (new2 & !MMIO_POWER_MASK) | (raw & MMIO_POWER_MASK) | MMIO_ENABLE_BIT;
            }
            plan.mmio_reg1 = (new1 != orig1).then_some(new1);
            plan.mmio_reg2 = (new2 != orig2).then_some(new2);
        }
        Ok(plan)
    }

    fn write_dword_verified(
        backend: &dyn CpuDriverBackend,
        addr: u64,
        value: u32,
        mask: u32,
    ) -> bool {
        backend.write_physical_dword(addr, value)
            && backend
                .read_physical_dword(addr)
                .is_some_and(|rb| (rb & mask) == (value & mask))
    }

    /// Sparse counterpart of [`Self::execute_combined_transaction`]: writes only the registers
    /// whose requested fields change, verifies each by readback, and restores every written
    /// register on failure. Any pre-write register read failure aborts before mutation.
    pub fn execute_masked_transaction(
        backend: &dyn CpuDriverBackend,
        mchbar_base: u64,
        request: PowerLimitWriteRequest,
        static_pl1_floor_watts: Option<i32>,
        static_pl2_floor_watts: Option<i32>,
    ) -> CombinedTransactionResult {
        let fail = |status: String| CombinedTransactionResult {
            success: false,
            msr_updated: false,
            mmio_updated: false,
            rollback_attempted: false,
            rollback_succeeded: true,
            status,
        };
        if !backend.is_initialized() {
            return fail("CPU driver is not ready.".to_string());
        }
        let (Some(units), Some(orig_msr)) = (
            backend.read_msr(MSR_RAPL_POWER_UNIT),
            backend.read_msr(MSR_PKG_POWER_LIMIT),
        ) else {
            return fail("Could not read CPU power limits.".to_string());
        };
        let mmio = if mchbar_base != 0 {
            let (Some(r1), Some(r2)) = (
                backend.read_physical_dword(mchbar_base + MMIO_PL1_OFFSET),
                backend.read_physical_dword(mchbar_base + MMIO_PL2_OFFSET),
            ) else {
                return fail("Could not read CPU power registers.".to_string());
            };
            Some((r1, r2))
        } else {
            None
        };
        let plan = match Self::plan_masked_power_limits(
            units,
            orig_msr,
            mmio,
            request,
            static_pl1_floor_watts,
            static_pl2_floor_watts,
        ) {
            Ok(plan) => plan,
            Err(status) => return fail(status),
        };
        Self::apply_masked_plan(backend, mchbar_base, plan)
    }

    /// Commit immediately under the same driver permit that captured the originals and planned the write.
    pub fn apply_masked_plan(
        backend: &dyn CpuDriverBackend,
        mchbar_base: u64,
        mut plan: MaskedPowerLimitPlan,
    ) -> CombinedTransactionResult {
        Self::apply_masked_plan_tracked(backend, mchbar_base, &mut plan)
    }

    /// On incomplete rollback, retain only registers whose restoration is unconfirmed.
    /// The caller can then track ownership without claiming untouched firmware fields.
    pub fn apply_masked_plan_tracked(
        backend: &dyn CpuDriverBackend,
        mchbar_base: u64,
        plan: &mut MaskedPowerLimitPlan,
    ) -> CombinedTransactionResult {
        let (orig_msr, mmio, request) = (plan.orig_msr, plan.mmio, plan.request);
        let fail = |status| CombinedTransactionResult {
            success: false,
            msr_updated: false,
            mmio_updated: false,
            rollback_attempted: false,
            rollback_succeeded: true,
            status,
        };
        if mmio.is_some() != (mchbar_base != 0) || !backend.is_initialized() {
            return fail("CPU power registers unavailable or changed since planning.".to_string());
        }
        let fmt_field = |v: Option<String>| v.unwrap_or_else(|| "unchanged".to_string());
        let summary = format!(
            "PL1={}, PL2={}, Tau={}",
            fmt_field(request.pl1_watts.map(|w| format!("{w}W"))),
            fmt_field(request.pl2_watts.map(|w| format!("{w}W"))),
            fmt_field(request.tau_seconds.map(|t| format!("{t}s"))),
        );
        if plan.is_noop() {
            return CombinedTransactionResult {
                success: true,
                msr_updated: false,
                mmio_updated: false,
                rollback_attempted: false,
                rollback_succeeded: true,
                status: format!("CPU power limits already applied: {summary}."),
            };
        }
        if plan.msr.is_some() && (orig_msr & MSR_610_LOCK_BIT) != 0 {
            return fail("CPU power limits are locked in BIOS.".to_string());
        }
        let mmio_write = plan.mmio_reg1.is_some() || plan.mmio_reg2.is_some();
        if mmio_write && mmio.is_some_and(|(_, r2)| (r2 & MMIO_PL_LOCK_BIT) != 0) {
            return fail("CPU power limits are locked in hardware.".to_string());
        }

        if let Some(target) = plan.msr {
            let matched = backend.write_msr(MSR_PKG_POWER_LIMIT, target)
                && backend.read_msr(MSR_PKG_POWER_LIMIT).is_some_and(|rb| {
                    (rb & MSR_610_WRITABLE_MASK) == (target & MSR_610_WRITABLE_MASK)
                });
            if !matched {
                let rb_ok = Self::rollback_msr_verified(backend, orig_msr);
                plan.mmio_reg1 = None;
                plan.mmio_reg2 = None;
                if rb_ok {
                    plan.msr = None;
                }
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

        if let Some((orig1, orig2)) = mmio
            && mmio_write
        {
            let reg1_addr = mchbar_base + MMIO_PL1_OFFSET;
            let reg2_addr = mchbar_base + MMIO_PL2_OFFSET;
            let mut attempted1 = false;
            let mut attempted2 = false;
            let mut verified = true;
            if let Some(new1) = plan.mmio_reg1 {
                attempted1 = true;
                verified =
                    Self::write_dword_verified(backend, reg1_addr, new1, MMIO_REG1_VERIFY_MASK);
            }
            if verified && let Some(new2) = plan.mmio_reg2 {
                attempted2 = true;
                verified =
                    Self::write_dword_verified(backend, reg2_addr, new2, MMIO_REG2_VERIFY_MASK);
            }
            if !verified {
                let (reg1_rb, reg2_rb) = Self::rollback_mmio_fields(
                    backend,
                    mchbar_base,
                    attempted1.then_some(orig1),
                    attempted2.then_some(orig2),
                );
                let msr_rb = plan.msr.is_none() || Self::rollback_msr_verified(backend, orig_msr);
                if reg1_rb {
                    plan.mmio_reg1 = None;
                }
                if reg2_rb {
                    plan.mmio_reg2 = None;
                }
                if msr_rb {
                    plan.msr = None;
                }
                let rb_ok = reg1_rb && reg2_rb && msr_rb;
                return CombinedTransactionResult {
                    success: false,
                    msr_updated: false,
                    mmio_updated: false,
                    rollback_attempted: true,
                    rollback_succeeded: rb_ok,
                    status: if rb_ok {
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
            msr_updated: plan.msr.is_some(),
            mmio_updated: mmio_write,
            rollback_attempted: false,
            rollback_succeeded: true,
            status: format!("CPU power limits set: {summary}."),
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
    pub gpu_delta_watts: Option<i32>,
    pub gpu_dynamic_boost_watts: Option<i32>,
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
    /// Factory record names and Acer mode bytes in diagnostics display order.
    pub const MODE_LIST: &[(&str, u8)] = &[
        ("Eco", 6),
        ("Quiet", 0),
        ("Balanced", 1),
        ("Performance", 4),
        ("Turbo", 5),
    ];

    fn snap_5(watts: u8, max_watts: i32) -> i32 {
        let clamped = (watts as i32).clamp(0, max_watts);
        ((clamped as f64 / 5.0).round() as i32) * 5
    }

    /// Reads only stored Predator profiles. An absent table is distinct from a
    /// failed or unstable read, which must abort calibration even if WMI is available.
    pub fn read_erm4_modes(
        memory: &dyn PhysicalMemoryByteAccess,
        acpi: &dyn AcpiTableProvider,
        erm4: &mut AcerErm4Table,
        gpu_baseline_watts: Option<i32>,
        cpu_boost: Option<bool>,
    ) -> Result<Option<Vec<FactoryModeBaseline>>, String> {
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
                    gpu_delta_watts: Some(gpu_delta),
                    gpu_dynamic_boost_watts: Some(gpu_db),
                    gpu_watts: gpu_baseline_watts.map(|b| b + gpu_delta + gpu_db),
                });
            }
            return Ok(Some(captured));
        }
        Ok(None)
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

        if let Some(captured) =
            Self::read_erm4_modes(memory, acpi, erm4, gpu_baseline_watts, cpu_boost)?
        {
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
                tau_seconds: tau.clamp(0, INFINITE_TAU_SLIDER_VALUE),
                gpu_delta_watts: None,
                gpu_dynamic_boost_watts: None,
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

/// Per-logical-processor CPUID observation used for pure, testable P-core discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogicalCoreProbe {
    pub logical_processor: usize,
    /// `CPUID.(0x1A, 0).EAX >> 24` (`0x40` = Intel Performance core / P-core).
    pub core_type: u8,
    /// `CPUID.(0x1F, 0).EAX & 0x1F` (bit shift from logical APIC ID to physical core ID).
    pub smt_width_shift: u32,
    /// `CPUID.(0x1F, 0).EBX & 0xFFFF` (logical threads in this physical core; 1 = non-SMT, 2 = SMT).
    pub smt_count: u16,
    /// `CPUID.(0x1F, 0).EDX` (x2APIC ID).
    pub apic_id: u32,
}

/// Planning, topology discovery, qualification, and transactional execution for
/// Intel OC mailbox (`MSR 0x150`) per-physical-P-core max turbo ratio overrides.
///
/// Qualification is **processor-dependent**, not tied to Acer model, BIOS version, or EC version:
/// - `GenuineIntel` family `6` hybrid models sharing the `0x1C`/`0x1D` OC mailbox protocol
///   (Alder Lake, Raptor Lake, Meteor Lake, Arrow Lake, Panther Lake).
/// - Live CPUID hybrid flag (`0x07:EDX[15]`), leaf `0x1A` P-core type (`0x40`), and leaf `0x1F`
///   x2APIC topology with SMT sibling deduplication.
/// - Runtime `Global\Access_Intel_OC_Mailbox` serialization, `MSR 0x194` bit 20 OC-lock gate,
///   `MSR 0xCE` LFM minimum ratio, mailbox `0x1C` status + fused-ratio check, verified `0x1D`
///   readback, and reverse-order rollback on failure.
#[derive(Debug, Default)]
pub struct CpuAdvancedTuning;

/// Thread-affine RAII guard for `Global\Access_Intel_OC_Mailbox`.
struct OcMailboxMutexGuard {
    handle: HANDLE,
    _not_send: PhantomData<*mut ()>,
}

impl OcMailboxMutexGuard {
    fn acquire(timeout_ms: u32) -> Result<Self, String> {
        // CreateMutexW requests full control on an existing mutex. Other clients
        // may only have the rights needed to wait and release it.
        let access = SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE;
        // SAFETY: Static UTF-16 name, default security, no initial ownership.
        let handle = unsafe {
            CreateMutexExW(None, w!("Global\\Access_Intel_OC_Mailbox"), 0, access.0)
        }
        .map_err(|err| format!("Could not open the Intel OC mailbox mutex: {err}"))?;
        // SAFETY: Valid mutex handle owned by this guard; wait is bounded by `timeout_ms`.
        let wait = unsafe { WaitForSingleObject(handle, timeout_ms) };
        if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
            Ok(Self {
                handle,
                _not_send: PhantomData,
            })
        } else {
            let reason = if wait == WAIT_TIMEOUT {
                "The Intel OC mailbox is busy.".to_string()
            } else {
                format!(
                    "Could not wait for the Intel OC mailbox mutex: {}",
                    std::io::Error::last_os_error()
                )
            };
            // SAFETY: Wait did not acquire ownership; close handle without releasing.
            unsafe {
                let _ = CloseHandle(handle);
            }
            Err(reason)
        }
    }
}

impl Drop for OcMailboxMutexGuard {
    fn drop(&mut self) {
        // SAFETY: Ownership was acquired on this same thread (`!Send`); release then close.
        unsafe {
            let _ = ReleaseMutex(self.handle);
            let _ = CloseHandle(self.handle);
        }
    }
}

impl CpuAdvancedTuning {
    pub const CONFIGURATION_KEY: &'static str = "AdvancedCpuTuning";
    pub const MAILBOX_MSR: u32 = 0x150;
    pub const OC_LOCK_MSR: u32 = 0x194;
    pub const OC_LOCK_BIT: u64 = 1 << 20;
    pub const MAILBOX_BUSY: u64 = 1 << 63;
    pub const CMD_READ_RATIO: u8 = 0x1C;
    pub const CMD_WRITE_RATIO: u8 = 0x1D;
    pub const MAX_PCORE_ENTRIES: usize = 16;
    pub const MAILBOX_WAIT_IDLE_TIMEOUT: Duration = Duration::from_millis(50);
    pub const MUTEX_WAIT_TIMEOUT_MS: u32 = 1_000;
    /// Historical PHN16S-71 (`Core Ultra 9 275HX`, Arrow Lake `0xC6`) P-core x2APIC map.
    pub const QUALIFIED_APIC_IDS: &[u32] = &[0, 8, 32, 40, 48, 56, 80, 88];
    /// Intel hybrid Core models using the OC Mailbox `0x150` `0x1C`/`0x1D` per-core ratio ABI.
    pub const QUALIFIED_INTEL_MODELS: &[i32] = &[
        0x97, 0x9A, // Alder Lake-S/HX, Alder Lake-P/H
        0xAA, 0xAC, // Meteor Lake-H/U, Meteor Lake-S / Arrow Lake-U
        0xB7, 0xBA, 0xBF, // Raptor Lake-S/HX, Raptor Lake-P/H, Raptor Lake-S refresh
        0xC5, 0xC6, // Arrow Lake-H, Arrow Lake-S/HX
        0xCC, // Panther Lake
    ];

    /// Processor-only qualification gate (no laptop model, BIOS, or EC string check).
    pub fn is_qualified_cpu_family_model(family: i32, model: i32) -> bool {
        family == 6 && Self::QUALIFIED_INTEL_MODELS.contains(&model)
    }

    /// Checks whether the host CPU is a qualified Intel hybrid processor on Windows x86_64.
    pub fn is_qualified_platform() -> bool {
        if !cfg!(all(windows, target_arch = "x86_64")) {
            return false;
        }
        let Some((family, model)) = IntelTccTempMasks::try_get_intel_family_model() else {
            return false;
        };
        if !Self::is_qualified_cpu_family_model(family, model) {
            return false;
        }
        #[cfg(target_arch = "x86_64")]
        {
            let max_leaf = core::arch::x86_64::__cpuid(0).eax;
            if max_leaf < 0x1F {
                return false;
            }
            let leaf7 = core::arch::x86_64::__cpuid_count(0x07, 0);
            // CPUID.07H:EDX[15] indicates a hybrid architecture (leaf 0x1A valid).
            (leaf7.edx & (1 << 15)) != 0
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            false
        }
    }

    /// Verifies there is a single physical processor package (laptop/single-socket systems).
    pub fn has_single_processor_package() -> bool {
        let mut required_len = 0u32;
        // SAFETY: First call queries required byte size with null buffer.
        let _ = unsafe {
            GetLogicalProcessorInformationEx(RelationProcessorPackage, None, &mut required_len)
        };
        if required_len == 0 || required_len > 1024 * 1024 {
            return false;
        }
        let unit = std::mem::size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
        let count = (required_len as usize).div_ceil(unit);
        let mut buf = vec![SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX::default(); count];
        let mut actual_len = required_len;
        // SAFETY: `buf` is properly aligned for `SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX`
        // and covers at least `actual_len` bytes.
        let ok = unsafe {
            GetLogicalProcessorInformationEx(
                RelationProcessorPackage,
                Some(buf.as_mut_ptr()),
                &mut actual_len,
            )
        };
        if ok.is_err() || actual_len == 0 {
            return false;
        }
        let byte_ptr = buf.as_ptr().cast::<u8>();
        let mut offset = 0usize;
        let mut packages = 0usize;
        while offset + 8 <= actual_len as usize {
            // SAFETY: Offset stays within initialized bytes written by Windows; `Size` is at byte 4.
            let size = unsafe {
                let rec = byte_ptr
                    .add(offset)
                    .cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
                (*rec).Size as usize
            };
            if size < 8 || offset + size > actual_len as usize {
                return false;
            }
            packages += 1;
            offset += size;
        }
        packages == 1
    }

    /// Deduplicates SMT siblings and returns physical P-cores ordered by x2APIC ID.
    pub fn select_p_core_targets(
        probes: &[LogicalCoreProbe],
    ) -> Result<Vec<CoreRatioTarget>, String> {
        let mut by_core: BTreeMap<u32, CoreRatioTarget> = BTreeMap::new();
        for &probe in probes {
            if probe.core_type != 0x40 {
                continue;
            }
            if !matches!(probe.smt_count, 1 | 2) || probe.smt_width_shift >= 32 {
                return Err("The P-core topology could not be verified.".to_string());
            }
            let core_id = probe.apic_id >> probe.smt_width_shift;
            by_core
                .entry(core_id)
                .and_modify(|existing| {
                    if probe.apic_id < existing.apic_id {
                        *existing = CoreRatioTarget {
                            logical_processor: probe.logical_processor,
                            apic_id: probe.apic_id,
                        };
                    }
                })
                .or_insert(CoreRatioTarget {
                    logical_processor: probe.logical_processor,
                    apic_id: probe.apic_id,
                });
        }
        let mut ordered: Vec<CoreRatioTarget> = by_core.into_values().collect();
        ordered.sort_by_key(|t| t.apic_id);
        if ordered.is_empty() || ordered.len() > Self::MAX_PCORE_ENTRIES {
            return Err("Advanced CPU tuning found an unqualified P-core map.".to_string());
        }
        Ok(ordered)
    }

    /// Reads the live hybrid P-core topology on the host processor.
    pub fn read_qualified_topology() -> Result<Vec<CoreRatioTarget>, String> {
        if !Self::is_qualified_platform() {
            return Err("Advanced CPU tuning is unavailable for this CPU.".to_string());
        }
        if !Self::has_single_processor_package() {
            return Err("Advanced CPU tuning requires a single-package CPU topology.".to_string());
        }
        // SAFETY: Queries active logical processor count across all groups.
        let logical_count = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) } as usize;
        if logical_count == 0 || logical_count > 256 {
            return Err("Advanced CPU tuning could not enumerate logical processors.".to_string());
        }
        #[cfg(target_arch = "x86_64")]
        {
            let mut probes = Vec::with_capacity(logical_count);
            for lp in 0..logical_count {
                let pin = ThreadAffinityScope::pin(Some(lp));
                if !pin.is_pinned() {
                    return Err(
                        "Could not pin a processor during CPU tuning discovery.".to_string()
                    );
                }
                let leaf1a = core::arch::x86_64::__cpuid_count(0x1A, 0);
                let core_type = (leaf1a.eax >> 24) as u8;
                if core_type != 0x40 {
                    continue;
                }
                let leaf1f = core::arch::x86_64::__cpuid_count(0x1F, 0);
                probes.push(LogicalCoreProbe {
                    logical_processor: lp,
                    core_type,
                    smt_width_shift: leaf1f.eax & 0x1F,
                    smt_count: (leaf1f.ebx & 0xFFFF) as u16,
                    apic_id: leaf1f.edx,
                });
            }
            Self::select_p_core_targets(&probes)
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            Err("Advanced CPU tuning requires x86_64.".to_string())
        }
    }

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

    /// Validates, plans, applies, verifies, and (on failure) rolls back per-P-core max ratio
    /// overrides against the live host CPU and `Global\Access_Intel_OC_Mailbox`.
    pub fn apply(
        backend: &dyn CpuDriverBackend,
        requests: &[(String, Option<i32>)],
    ) -> Result<usize, String> {
        let topology = Self::read_qualified_topology()?;
        let _mutex = OcMailboxMutexGuard::acquire(Self::MUTEX_WAIT_TIMEOUT_MS)?;
        Self::apply_with_topology(backend, &topology, requests, |target| {
            let pin = ThreadAffinityScope::pin(Some(target.logical_processor));
            #[cfg(target_arch = "x86_64")]
            {
                if pin.is_pinned()
                    && core::arch::x86_64::__cpuid_count(0x1F, 0).edx == target.apic_id
                {
                    return Ok(pin);
                }
            }
            #[cfg(not(target_arch = "x86_64"))]
            {
                let _ = pin;
            }
            Err(format!(
                "Could not verify affinity to APIC {}.",
                target.apic_id
            ))
        })
    }

    /// Pure/injectable execution path used by both production [`Self::apply`] and unit tests.
    pub fn apply_with_topology<G>(
        backend: &dyn CpuDriverBackend,
        topology: &[CoreRatioTarget],
        requests: &[(String, Option<i32>)],
        mut pin_target: impl FnMut(CoreRatioTarget) -> Result<G, String>,
    ) -> Result<usize, String> {
        if requests.is_empty() || requests.len() > Self::MAX_PCORE_ENTRIES {
            return Err(format!(
                "Advanced CPU tuning requires one to {} P-core entries.",
                Self::MAX_PCORE_ENTRIES
            ));
        }
        if topology.is_empty() || topology.len() > Self::MAX_PCORE_ENTRIES {
            return Err("Advanced CPU tuning found an unqualified P-core map.".to_string());
        }
        let oc_lock = backend
            .read_msr(Self::OC_LOCK_MSR)
            .ok_or_else(|| format!("Could not read CPU MSR 0x{:X}.", Self::OC_LOCK_MSR))?;
        if (oc_lock & Self::OC_LOCK_BIT) != 0 {
            return Err("The Intel OC mailbox is locked.".to_string());
        }
        let platform_info = backend
            .read_msr(MSR_PLATFORM_INFO)
            .ok_or_else(|| format!("Could not read CPU MSR 0x{MSR_PLATFORM_INFO:X}."))?;
        let minimum_ratio = ((platform_info >> 48) & 0xFF) as i32;
        if minimum_ratio == 0 {
            return Err("The minimum operating ratio could not be read.".to_string());
        }

        let mut plan = Vec::with_capacity(requests.len());
        let mut seen = 0u32;
        for (ordinal, maybe_ratio) in requests {
            let Ok(index) = ordinal.parse::<usize>() else {
                return Err("Advanced CPU tuning contains an invalid P-core entry.".to_string());
            };
            if index >= topology.len() || ordinal != &index.to_string() {
                return Err("Advanced CPU tuning contains an invalid P-core entry.".to_string());
            }
            if (seen & (1u32 << index)) != 0 {
                return Err("Advanced CPU tuning contains duplicate P-core entries.".to_string());
            }
            seen |= 1u32 << index;
            let Some(requested_ratio) = *maybe_ratio else {
                return Err("Advanced CPU tuning contains an invalid P-core entry.".to_string());
            };
            let target = topology[index];
            let _pin = pin_target(target)?;
            let current_value = Self::transact_mailbox(backend, Self::CMD_READ_RATIO, 0)?;
            Self::plan_ratio(
                &mut plan,
                target,
                requested_ratio,
                minimum_ratio,
                current_value,
            )?;
        }

        Self::apply_plan(&plan, |change| {
            let _pin = pin_target(change.target)?;
            let current = Self::transact_mailbox(backend, Self::CMD_READ_RATIO, 0)?;
            if current == change.after {
                return Ok(());
            }
            if current != change.before {
                return Err(format!(
                    "Advanced CPU tuning changed outside this transaction on APIC {}.",
                    change.target.apic_id
                ));
            }
            Self::transact_mailbox(backend, Self::CMD_WRITE_RATIO, change.after & 0xFF)?;
            if Self::transact_mailbox(backend, Self::CMD_READ_RATIO, 0)? != change.after {
                return Err(format!(
                    "Advanced CPU tuning readback differed on APIC {}.",
                    change.target.apic_id
                ));
            }
            Ok(())
        })?;
        Ok(plan.len())
    }

    fn wait_mailbox_idle(backend: &dyn CpuDriverBackend) -> Result<u64, String> {
        let started = Instant::now();
        let mut spins = 0u32;
        loop {
            let value = backend
                .read_msr(Self::MAILBOX_MSR)
                .ok_or_else(|| format!("Could not read CPU MSR 0x{:X}.", Self::MAILBOX_MSR))?;
            if (value & Self::MAILBOX_BUSY) == 0 {
                return Ok(value);
            }
            if started.elapsed() >= Self::MAILBOX_WAIT_IDLE_TIMEOUT {
                return Err("The Intel OC mailbox did not become idle.".to_string());
            }
            spins = spins.saturating_add(1);
            if spins < 4 {
                std::hint::spin_loop();
            } else if spins < 16 {
                std::thread::yield_now();
            } else {
                std::thread::sleep(std::time::Duration::from_micros(250));
            }
        }
    }

    fn transact_mailbox(
        backend: &dyn CpuDriverBackend,
        command: u8,
        data: u32,
    ) -> Result<u32, String> {
        Self::wait_mailbox_idle(backend)?;
        let request = Self::MAILBOX_BUSY | ((command as u64) << 32) | (data as u64);
        if !backend.write_msr(Self::MAILBOX_MSR, request) {
            return Err(format!(
                "The CPU driver rejected Intel OC mailbox command 0x{command:02X}."
            ));
        }
        let reply = Self::wait_mailbox_idle(backend)?;
        let confirm = backend
            .read_msr(Self::MAILBOX_MSR)
            .ok_or_else(|| format!("Could not read CPU MSR 0x{:X}.", Self::MAILBOX_MSR))?;
        let status = ((reply >> 32) & 0xFF) as u8;
        if reply != confirm || status != 0 {
            return Err(format!(
                "Intel OC mailbox command 0x{command:02X} did not verify (status 0x{status:02X})."
            ));
        }
        Ok(reply as u32)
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
        dword_writes: std::cell::RefCell<Vec<u64>>,
        stuck_dwords: Vec<u64>,
        reject_dword_write: Option<u64>,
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
                dword_writes: std::cell::RefCell::new(Vec::new()),
                stuck_dwords: Vec::new(),
                reject_dword_write: None,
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
            self.dword_writes.borrow_mut().push(addr);
            if self.reject_dword_write == Some(addr) {
                return false;
            }
            if !self.stuck_dwords.contains(&addr) {
                self.dwords.borrow_mut().insert(addr, value);
            }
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

    const SPARSE_BASE: u64 = 0xFED1_0000;
    const SPARSE_REG1: u64 = SPARSE_BASE + MMIO_PL1_OFFSET;
    const SPARSE_REG2: u64 = SPARSE_BASE + MMIO_PL2_OFFSET;
    // PHN16S-71 firmware: MSR PL1 85 W / PL2 115 W, MMIO PL1 65 W / PL2 115 W, distinct Tau.
    const PHN_MSR: u64 = 680
        | MSR_610_PL1_ENABLE_BIT
        | (0x6E << MSR_610_PL1_TIME_SHIFT)
        | (920 << MSR_610_PL2_POWER_SHIFT)
        | MSR_610_PL2_ENABLE_BIT
        | (1 << 50);
    const PHN_REG1: u32 = 520 | MMIO_ENABLE_BIT | (0x50 << MMIO_TIME_SHIFT) | (1 << 30);
    const PHN_REG2: u32 = 920 | MMIO_ENABLE_BIT;

    fn phn16s_power_limits() -> FakeCpuBackend {
        let backend = FakeCpuBackend::new();
        backend.msrs.borrow_mut().extend([
            (MSR_RAPL_POWER_UNIT, make_units(3, 10)),
            (MSR_PKG_POWER_LIMIT, PHN_MSR),
        ]);
        backend
            .dwords
            .borrow_mut()
            .extend([(SPARSE_REG1, PHN_REG1), (SPARSE_REG2, PHN_REG2)]);
        backend
    }

    fn sparse_request(
        pl1: Option<i32>,
        pl2: Option<i32>,
        tau: Option<f64>,
    ) -> PowerLimitWriteRequest {
        PowerLimitWriteRequest {
            pl1_watts: pl1,
            pl2_watts: pl2,
            tau_seconds: tau,
        }
    }

    fn msr_610(backend: &FakeCpuBackend) -> u64 {
        backend.msrs.borrow()[&MSR_PKG_POWER_LIMIT]
    }

    fn dword(backend: &FakeCpuBackend, addr: u64) -> u32 {
        backend.dwords.borrow()[&addr]
    }

    #[test]
    fn masked_pl2_only_keeps_firmware_mmio_pl1_below_msr_pl1() {
        let backend = phn16s_power_limits();
        let res = CpuPowerLimitController::execute_masked_transaction(
            &backend,
            SPARSE_BASE,
            sparse_request(None, Some(120), None),
            Some(85),
            Some(115),
        );
        assert!(res.success, "{}", res.status);
        assert!(res.msr_updated && res.mmio_updated);
        let msr = msr_610(&backend);
        assert_eq!(
            msr & !MSR_610_PL2_POWER_MASK,
            PHN_MSR & !MSR_610_PL2_POWER_MASK
        );
        assert_eq!(
            (msr & MSR_610_PL2_POWER_MASK) >> MSR_610_PL2_POWER_SHIFT,
            960
        );
        // MMIO PL1 stays at the firmware 65 W instead of collapsing to the MSR 85 W.
        assert_eq!(dword(&backend, SPARSE_REG1), PHN_REG1);
        assert_eq!(dword(&backend, SPARSE_REG2), 960 | MMIO_ENABLE_BIT);
        assert_eq!(*backend.dword_writes.borrow(), vec![SPARSE_REG2]);
        assert_eq!(backend.write_msr_count.get(), 1);
    }

    #[test]
    fn masked_tau_only_changes_only_time_window_bits() {
        let backend = phn16s_power_limits();
        let units = make_units(3, 10);
        let tau = CpuPowerLimitController::encode_tau(16.0, units);
        assert_ne!(tau, 0x6E);
        assert_ne!(tau, 0x50);
        let res = CpuPowerLimitController::execute_masked_transaction(
            &backend,
            SPARSE_BASE,
            sparse_request(None, None, Some(16.0)),
            None,
            None,
        );
        assert!(res.success, "{}", res.status);
        assert_eq!(msr_610(&backend), PHN_MSR);
        assert_eq!(backend.write_msr_count.get(), 0);
        assert_eq!(
            dword(&backend, SPARSE_REG1),
            (PHN_REG1 & !MMIO_TIME_MASK) | ((tau as u32) << MMIO_TIME_SHIFT)
        );
        assert_eq!(dword(&backend, SPARSE_REG2), PHN_REG2);
        assert_eq!(*backend.dword_writes.borrow(), vec![SPARSE_REG1]);
    }

    #[test]
    fn masked_pl1_only_keeps_pl2_enable_and_mmio_tau_raw() {
        let backend = phn16s_power_limits();
        let msr_pl2_off = PHN_MSR & !MSR_610_PL2_ENABLE_BIT;
        let reg2_off = PHN_REG2 & !MMIO_ENABLE_BIT;
        backend
            .msrs
            .borrow_mut()
            .insert(MSR_PKG_POWER_LIMIT, msr_pl2_off);
        backend.dwords.borrow_mut().insert(SPARSE_REG2, reg2_off);
        let res = CpuPowerLimitController::execute_masked_transaction(
            &backend,
            SPARSE_BASE,
            sparse_request(Some(90), None, None),
            Some(85),
            Some(115),
        );
        assert!(res.success, "{}", res.status);
        let msr = msr_610(&backend);
        assert_eq!(msr & MSR_610_PL1_POWER_MASK, 720);
        assert_ne!(msr & MSR_610_PL1_ENABLE_BIT, 0);
        assert_eq!(msr & MSR_610_PL2_ENABLE_BIT, 0);
        assert_eq!(
            msr & !MSR_610_PL1_POWER_MASK,
            msr_pl2_off & !MSR_610_PL1_POWER_MASK
        );
        assert_eq!(
            dword(&backend, SPARSE_REG1),
            (PHN_REG1 & !MMIO_POWER_MASK) | 720
        );
        assert_eq!(dword(&backend, SPARSE_REG2), reg2_off);
        assert_eq!(*backend.dword_writes.borrow(), vec![SPARSE_REG1]);
    }

    #[test]
    fn masked_unchanged_request_skips_every_register_write() {
        let backend = phn16s_power_limits();
        let plan = CpuPowerLimitController::plan_masked_power_limits(
            make_units(3, 10),
            PHN_MSR,
            Some((PHN_REG1, PHN_REG2)),
            sparse_request(None, Some(115), None),
            None,
            None,
        )
        .unwrap();
        assert!(plan.is_noop());
        let res = CpuPowerLimitController::execute_masked_transaction(
            &backend,
            SPARSE_BASE,
            sparse_request(None, Some(115), None),
            None,
            None,
        );
        assert!(res.success);
        assert!(!res.msr_updated && !res.mmio_updated);
        assert_eq!(backend.write_msr_count.get(), 0);
        assert!(backend.dword_writes.borrow().is_empty());

        // Without verified floors the matching MMIO value is sufficient.
        let res = CpuPowerLimitController::execute_masked_transaction(
            &backend,
            SPARSE_BASE,
            sparse_request(Some(65), None, None),
            None,
            None,
        );
        assert!(res.success && !res.msr_updated && !res.mmio_updated);
        assert_eq!(msr_610(&backend), PHN_MSR);
        assert!(backend.dword_writes.borrow().is_empty());
    }

    #[test]
    fn masked_static_floors_apply_per_requested_field_to_msr_only() {
        let floors = (Some(85), Some(115));

        let backend = phn16s_power_limits();
        let res = CpuPowerLimitController::execute_masked_transaction(
            &backend,
            SPARSE_BASE,
            sparse_request(Some(60), None, None),
            floors.0,
            floors.1,
        );
        assert!(
            res.success && !res.msr_updated && res.mmio_updated,
            "{}",
            res.status
        );
        assert_eq!(msr_610(&backend), PHN_MSR);
        assert_eq!(
            dword(&backend, SPARSE_REG1),
            (PHN_REG1 & !MMIO_POWER_MASK) | 480
        );
        assert_eq!(dword(&backend, SPARSE_REG2), PHN_REG2);

        let res = CpuPowerLimitController::execute_masked_transaction(
            &backend,
            SPARSE_BASE,
            sparse_request(None, Some(100), None),
            floors.0,
            floors.1,
        );
        assert!(res.success && !res.msr_updated, "{}", res.status);
        assert_eq!(msr_610(&backend), PHN_MSR);
        assert_eq!(dword(&backend, SPARSE_REG2), 800 | MMIO_ENABLE_BIT);

        let res = CpuPowerLimitController::execute_masked_transaction(
            &backend,
            SPARSE_BASE,
            sparse_request(Some(90), None, None),
            floors.0,
            floors.1,
        );
        assert!(res.success && res.msr_updated, "{}", res.status);
        assert_eq!(
            msr_610(&backend) & !MSR_610_PL1_POWER_MASK,
            PHN_MSR & !MSR_610_PL1_POWER_MASK
        );
        assert_eq!(msr_610(&backend) & MSR_610_PL1_POWER_MASK, 720);
        assert_eq!(dword(&backend, SPARSE_REG1) & MMIO_POWER_MASK, 720);
        assert_eq!(dword(&backend, SPARSE_REG2), 800 | MMIO_ENABLE_BIT);

        let no_mmio = phn16s_power_limits();
        let res = CpuPowerLimitController::execute_masked_transaction(
            &no_mmio,
            0,
            sparse_request(Some(60), None, None),
            floors.0,
            floors.1,
        );
        assert!(!res.success && !res.rollback_attempted);
        assert_eq!(no_mmio.write_msr_count.get(), 0);
    }

    #[test]
    fn masked_full_request_matches_combined_transaction() {
        for (pl1, pl2, tau, floors) in [
            (60, 100, 28.0, (Some(85), Some(115))),
            (90, 140, 56.0, (Some(85), Some(115))),
            (90, 100, 8.0, (Some(85), Some(115))),
        ] {
            let combined = phn16s_power_limits();
            let masked = phn16s_power_limits();
            let c = CpuPowerLimitController::execute_combined_transaction(
                &combined,
                SPARSE_BASE,
                pl1,
                pl2,
                true,
                tau,
                floors.0,
                floors.1,
                false,
            );
            let m = CpuPowerLimitController::execute_masked_transaction(
                &masked,
                SPARSE_BASE,
                sparse_request(Some(pl1), Some(pl2), Some(tau)),
                floors.0,
                floors.1,
            );
            assert!(c.success && m.success, "{} / {}", c.status, m.status);
            assert_eq!(c.msr_updated, m.msr_updated, "{pl1}/{pl2}/{floors:?}");
            assert_eq!(*combined.msrs.borrow(), *masked.msrs.borrow());
            assert_eq!(*combined.dwords.borrow(), *masked.dwords.borrow());
        }
    }

    #[test]
    fn masked_pre_write_read_failure_or_lock_blocks_all_writes() {
        let backend = phn16s_power_limits();
        backend.dwords.borrow_mut().remove(&SPARSE_REG1);
        let res = CpuPowerLimitController::execute_masked_transaction(
            &backend,
            SPARSE_BASE,
            sparse_request(None, Some(120), None),
            Some(85),
            Some(115),
        );
        assert!(!res.success && !res.rollback_attempted);
        assert_eq!(backend.write_msr_count.get(), 0);
        assert!(backend.dword_writes.borrow().is_empty());
        assert_eq!(msr_610(&backend), PHN_MSR);

        let locked = phn16s_power_limits();
        locked
            .dwords
            .borrow_mut()
            .insert(SPARSE_REG2, PHN_REG2 | MMIO_PL_LOCK_BIT);
        let res = CpuPowerLimitController::execute_masked_transaction(
            &locked,
            SPARSE_BASE,
            sparse_request(None, Some(120), None),
            Some(85),
            Some(115),
        );
        assert!(!res.success && !res.rollback_attempted);
        assert_eq!(locked.write_msr_count.get(), 0);
        assert!(locked.dword_writes.borrow().is_empty());
    }

    #[test]
    fn failed_pl1_rollback_still_restores_pl2() {
        let mut backend = phn16s_power_limits();
        backend.reject_dword_write = Some(SPARSE_REG1);
        backend
            .dwords
            .borrow_mut()
            .insert(SPARSE_REG1, PHN_REG1 ^ 1);
        backend
            .dwords
            .borrow_mut()
            .insert(SPARSE_REG2, PHN_REG2 ^ 1);
        assert!(!CpuPowerLimitController::rollback_mmio_verified(
            &backend,
            SPARSE_BASE,
            PHN_REG1,
            PHN_REG2,
        ));
        assert_eq!(dword(&backend, SPARSE_REG2), PHN_REG2);
    }

    #[test]
    fn masked_incomplete_rollback_retains_only_unconfirmed_registers() {
        let mut backend = phn16s_power_limits();
        backend.reject_dword_write = Some(SPARSE_REG2);
        let mut plan = CpuPowerLimitController::plan_masked_power_limits(
            make_units(3, 10),
            PHN_MSR,
            Some((PHN_REG1, PHN_REG2)),
            sparse_request(Some(95), Some(120), None),
            Some(85),
            Some(115),
        )
        .unwrap();
        let reg2 = plan.mmio_targets().1.unwrap();
        let result =
            CpuPowerLimitController::apply_masked_plan_tracked(&backend, SPARSE_BASE, &mut plan);
        assert!(!result.success && result.rollback_attempted && !result.rollback_succeeded);
        assert_eq!(plan.msr_target(), None);
        assert_eq!(plan.mmio_targets(), (None, Some(reg2)));
        assert_eq!(msr_610(&backend), PHN_MSR);
        assert_eq!(dword(&backend, SPARSE_REG1), PHN_REG1);
    }

    #[test]
    fn masked_mmio_readback_failure_restores_only_written_registers() {
        let mut backend = phn16s_power_limits();
        backend.stuck_dwords.push(SPARSE_REG2);
        let res = CpuPowerLimitController::execute_masked_transaction(
            &backend,
            SPARSE_BASE,
            sparse_request(None, Some(120), None),
            Some(85),
            Some(115),
        );
        assert!(!res.success);
        assert!(
            res.rollback_attempted && res.rollback_succeeded,
            "{}",
            res.status
        );
        assert_eq!(msr_610(&backend), PHN_MSR);
        assert_eq!(dword(&backend, SPARSE_REG1), PHN_REG1);
        assert_eq!(dword(&backend, SPARSE_REG2), PHN_REG2);
        assert_eq!(
            *backend.dword_writes.borrow(),
            vec![SPARSE_REG2, SPARSE_REG2]
        );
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
    fn frequency_sample_uses_aperf_mperf_tsc_and_rejects_missing_tsc() {
        let sample = CpuTelemetryReader::compute_frequency_sample(
            1_200_000_000,
            600_000_000,
            1_200_000_000,
            0.5,
            2400.0,
        )
        .unwrap();
        assert_eq!(sample.active_frequency_mhz, 4800);
        assert_eq!(sample.effective_frequency_mhz, 2400);

        assert!(
            CpuTelemetryReader::compute_frequency_sample(600_000_000, 600_000_000, 0, 0.5, 2400.0)
                .is_none()
        );
        let halted =
            CpuTelemetryReader::compute_frequency_sample(0, 0, 1_000, 0.5, 2400.0).unwrap();
        assert_eq!(halted.active_frequency_mhz, 0);
        assert_eq!(halted.effective_frequency_mhz, 0);
    }

    #[test]
    fn topology_clocks_require_baseline_then_report_max_effective() {
        let clock = Arc::new(FakeClock::new(0, 0));
        let backend = FakeCpuBackend::new();
        backend.msrs.borrow_mut().insert(MSR_IA32_APERF, 100);
        backend.msrs.borrow_mut().insert(MSR_IA32_MPERF, 100);
        backend
            .msrs
            .borrow_mut()
            .insert(MSR_IA32_TIME_STAMP_COUNTER, 100);
        backend
            .msrs
            .borrow_mut()
            .insert(MSR_PLATFORM_INFO, 24u64 << 8);

        let reader = CpuTelemetryReader::new(clock.clone(), IntelTccTempMasks::DEFAULT, true);
        reader.set_reference_clock_mhz(2400.0);
        assert_eq!(
            reader.sample_topology_clocks(&backend, true, 1),
            (None, None, None, None)
        );

        clock.advance_ms(100);
        backend.msrs.borrow_mut().insert(MSR_IA32_APERF, 1_100);
        backend.msrs.borrow_mut().insert(MSR_IA32_MPERF, 600);
        backend
            .msrs
            .borrow_mut()
            .insert(MSR_IA32_TIME_STAMP_COUNTER, 1_100);
        let clocks = reader.sample_topology_clocks(&backend, true, 1);
        assert_eq!(clocks.0.or(clocks.1), Some(4800));
        assert_eq!(clocks.2.or(clocks.3), Some(2400));
    }

    #[test]
    fn qualified_vid_rejects_unsupported_models_and_zero_vid_field() {
        let clock = Arc::new(FakeClock::new(0, 0));
        let backend = FakeCpuBackend::new();
        backend
            .msrs
            .borrow_mut()
            .insert(MSR_IA32_PERF_STATUS, 8192u64 << 32);
        let reader = CpuTelemetryReader::new(clock, IntelTccTempMasks::DEFAULT, true);
        assert_eq!(
            reader.read_core_voltage_vid(&backend, Some((6, 0xC6))),
            Some(1.0)
        );
        assert_eq!(
            reader.read_core_voltage_vid(&backend, Some((6, 0xB7))),
            None
        );
        backend
            .msrs
            .borrow_mut()
            .insert(MSR_IA32_PERF_STATUS, 45u64 << 8);
        assert_eq!(
            reader.read_core_voltage_vid(&backend, Some((6, 0xC5))),
            None
        );
    }

    #[test]
    fn reference_clock_falls_back_to_platform_info_ratio() {
        let backend = FakeCpuBackend::new();
        backend
            .msrs
            .borrow_mut()
            .insert(MSR_PLATFORM_INFO, 24u64 << 8);
        // Host CPUID leaf 0x16 may succeed; MSR fallback is still valid when discovery returns a clock.
        let discovered = CpuTelemetryReader::discover_reference_clock_mhz(Some(&backend));
        assert!(discovered.is_some_and(|mhz| mhz > 100.0 && mhz < 10_000.0));
    }

    #[test]
    #[ignore = "briefly acquires the shared Intel OC mailbox mutex without accessing MSRs"]
    fn advanced_tuning_shared_mailbox_mutex_excludes_other_threads_and_releases() {
        let held = OcMailboxMutexGuard::acquire(CpuAdvancedTuning::MUTEX_WAIT_TIMEOUT_MS)
            .expect("open and acquire the shared mailbox mutex");
        let blocked = std::thread::spawn(|| OcMailboxMutexGuard::acquire(0).err())
            .join()
            .unwrap();
        assert_eq!(blocked.as_deref(), Some("The Intel OC mailbox is busy."));
        drop(held);
        std::thread::spawn(|| {
            let _guard = OcMailboxMutexGuard::acquire(CpuAdvancedTuning::MUTEX_WAIT_TIMEOUT_MS)
                .expect("another thread should acquire the released mailbox mutex");
        })
        .join()
        .unwrap();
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

    #[test]
    fn advanced_tuning_qualifies_hybrid_intel_models_independent_of_bios_or_ec() {
        for model in [0x97, 0x9A, 0xAA, 0xAC, 0xB7, 0xBA, 0xBF, 0xC5, 0xC6, 0xCC] {
            assert!(
                CpuAdvancedTuning::is_qualified_cpu_family_model(6, model),
                "expected model 0x{model:X} qualified"
            );
        }
        assert!(!CpuAdvancedTuning::is_qualified_cpu_family_model(6, 0x8E));
        assert!(!CpuAdvancedTuning::is_qualified_cpu_family_model(6, 0xA5));
        assert!(!CpuAdvancedTuning::is_qualified_cpu_family_model(25, 0xC6));
    }

    #[test]
    fn advanced_tuning_topology_handles_non_smt_and_smt_p_cores() {
        // PHN16S-71 Arrow Lake-HX: 8 non-SMT P-cores + E-cores.
        let mut arl = Vec::new();
        for (idx, &apic) in CpuAdvancedTuning::QUALIFIED_APIC_IDS.iter().enumerate() {
            arl.push(LogicalCoreProbe {
                logical_processor: idx,
                core_type: 0x40,
                smt_width_shift: 1,
                smt_count: 1,
                apic_id: apic,
            });
        }
        arl.push(LogicalCoreProbe {
            logical_processor: 8,
            core_type: 0x20, // E-core ignored
            smt_width_shift: 1,
            smt_count: 1,
            apic_id: 16,
        });
        let arl_targets = CpuAdvancedTuning::select_p_core_targets(&arl).unwrap();
        let arl_apics: Vec<u32> = arl_targets.iter().map(|t| t.apic_id).collect();
        assert_eq!(arl_apics, CpuAdvancedTuning::QUALIFIED_APIC_IDS);

        // Raptor Lake-HX: 6 SMT P-cores (2 threads each) deduplicated to lowest sibling APIC ID.
        let mut rpl = Vec::new();
        for core in 0..6u32 {
            let base = core * 8;
            rpl.push(LogicalCoreProbe {
                logical_processor: (core * 2 + 1) as usize,
                core_type: 0x40,
                smt_width_shift: 1,
                smt_count: 2,
                apic_id: base + 1,
            });
            rpl.push(LogicalCoreProbe {
                logical_processor: (core * 2) as usize,
                core_type: 0x40,
                smt_width_shift: 1,
                smt_count: 2,
                apic_id: base,
            });
        }
        let rpl_targets = CpuAdvancedTuning::select_p_core_targets(&rpl).unwrap();
        assert_eq!(rpl_targets.len(), 6);
        assert!(
            rpl_targets
                .iter()
                .enumerate()
                .all(|(i, t)| t.apic_id == (i as u32) * 8)
        );

        // Invalid SMT count fails cleanly.
        let bad = [LogicalCoreProbe {
            logical_processor: 0,
            core_type: 0x40,
            smt_width_shift: 1,
            smt_count: 3,
            apic_id: 0,
        }];
        assert!(CpuAdvancedTuning::select_p_core_targets(&bad).is_err());
    }

    struct FakeOcMailboxBackend {
        oc_lock: u64,
        platform_info: u64,
        ratios: std::cell::RefCell<HashMap<u32, u32>>,
        active_apic: std::cell::Cell<u32>,
        mailbox: std::cell::Cell<u64>,
        read_status: u8,
        fail_write_for_apic: Option<u32>,
        corrupt_readback_for_apic: Option<u32>,
        writes: std::cell::RefCell<Vec<(u32, u32)>>,
    }

    impl CpuDriverBackend for FakeOcMailboxBackend {
        fn is_initialized(&self) -> bool {
            true
        }
        fn read_msr(&self, msr: u32) -> Option<u64> {
            match msr {
                CpuAdvancedTuning::OC_LOCK_MSR => Some(self.oc_lock),
                MSR_PLATFORM_INFO => Some(self.platform_info),
                CpuAdvancedTuning::MAILBOX_MSR => Some(self.mailbox.get()),
                _ => None,
            }
        }
        fn write_msr(&self, msr: u32, value: u64) -> bool {
            if msr != CpuAdvancedTuning::MAILBOX_MSR {
                return false;
            }
            let cmd = ((value >> 32) & 0xFF) as u8;
            let data = value as u32;
            let apic = self.active_apic.get();
            match cmd {
                CpuAdvancedTuning::CMD_READ_RATIO => {
                    let cur = *self.ratios.borrow().get(&apic).unwrap_or(&0);
                    self.mailbox
                        .set(((self.read_status as u64) << 32) | (cur as u64));
                    true
                }
                CpuAdvancedTuning::CMD_WRITE_RATIO => {
                    self.writes.borrow_mut().push((apic, data));
                    if self.fail_write_for_apic == Some(apic) && data == 48 {
                        return false;
                    }
                    let mut map = self.ratios.borrow_mut();
                    let entry = map.entry(apic).or_default();
                    let next = (*entry & !0xFF) | (data & 0xFF);
                    *entry = if self.corrupt_readback_for_apic == Some(apic) && data == 48 {
                        next ^ 1
                    } else {
                        next
                    };
                    self.mailbox.set(0);
                    true
                }
                _ => false,
            }
        }
        fn read_physical_dword(&self, _addr: u64) -> Option<u32> {
            None
        }
        fn write_physical_dword(&self, _addr: u64, _value: u32) -> bool {
            false
        }
        fn try_read_mchbar(&self) -> Option<u64> {
            None
        }
    }

    #[test]
    fn advanced_tuning_apply_checks_lock_status_ordinals_and_rolls_back() {
        let topo = vec![
            CoreRatioTarget {
                logical_processor: 0,
                apic_id: 0,
            },
            CoreRatioTarget {
                logical_processor: 1,
                apic_id: 8,
            },
        ];
        let make_backend = || FakeOcMailboxBackend {
            oc_lock: 0,
            platform_info: 8u64 << 48,
            ratios: std::cell::RefCell::new(HashMap::from([(0, 0x0012_3535), (8, 0x0000_3535)])),
            active_apic: std::cell::Cell::new(0),
            mailbox: std::cell::Cell::new(0),
            read_status: 0,
            fail_write_for_apic: None,
            corrupt_readback_for_apic: None,
            writes: std::cell::RefCell::new(Vec::new()),
        };

        // Locked OC mailbox rejects before any write.
        let locked = make_backend();
        let locked = FakeOcMailboxBackend {
            oc_lock: CpuAdvancedTuning::OC_LOCK_BIT,
            ..locked
        };
        assert!(
            CpuAdvancedTuning::apply_with_topology(
                &locked,
                &topo,
                &[("0".into(), Some(48))],
                |t| {
                    locked.active_apic.set(t.apic_id);
                    Ok(())
                }
            )
            .is_err()
        );
        assert!(locked.writes.borrow().is_empty());

        // Nonzero mailbox read status rejects before any write.
        let bad_status = FakeOcMailboxBackend {
            read_status: 0x01,
            ..make_backend()
        };
        assert!(
            CpuAdvancedTuning::apply_with_topology(
                &bad_status,
                &topo,
                &[("0".into(), Some(48))],
                |t| {
                    bad_status.active_apic.set(t.apic_id);
                    Ok(())
                }
            )
            .is_err()
        );
        assert!(bad_status.writes.borrow().is_empty());

        // Out-of-range or non-canonical ordinal rejected cleanly.
        let ok = make_backend();
        for bad_ord in ["2", "00", "-1", "abc"] {
            assert!(
                CpuAdvancedTuning::apply_with_topology(
                    &ok,
                    &topo,
                    &[(bad_ord.into(), Some(48))],
                    |t| {
                        ok.active_apic.set(t.apic_id);
                        Ok(())
                    }
                )
                .is_err()
            );
        }
        assert!(ok.writes.borrow().is_empty());

        // Happy path skips unchanged core 1 and preserves upper bits on core 0.
        let applied = CpuAdvancedTuning::apply_with_topology(
            &ok,
            &topo,
            &[("0".into(), Some(48)), ("1".into(), Some(53))],
            |t| {
                ok.active_apic.set(t.apic_id);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(applied, 1);
        assert_eq!(*ok.writes.borrow(), vec![(0, 48)]);
        assert_eq!(ok.ratios.borrow()[&0], 0x0012_3530);
        assert_eq!(ok.ratios.borrow()[&8], 0x0000_3535);

        // Driver rejection on second core rolls back both cores cleanly in reverse order.
        let rej = FakeOcMailboxBackend {
            fail_write_for_apic: Some(8),
            ..make_backend()
        };
        let rej_err = CpuAdvancedTuning::apply_with_topology(
            &rej,
            &topo,
            &[("0".into(), Some(50)), ("1".into(), Some(48))],
            |t| {
                rej.active_apic.set(t.apic_id);
                Ok(())
            },
        )
        .unwrap_err();
        assert!(rej_err.contains("rejected"));
        assert_eq!(rej.ratios.borrow()[&0], 0x0012_3535);
        assert_eq!(rej.ratios.borrow()[&8], 0x0000_3535);

        // Readback mismatch on second core still restores first core and flags unverified rollback.
        let rb = FakeOcMailboxBackend {
            corrupt_readback_for_apic: Some(8),
            ..make_backend()
        };
        let rb_err = CpuAdvancedTuning::apply_with_topology(
            &rb,
            &topo,
            &[("0".into(), Some(50)), ("1".into(), Some(48))],
            |t| {
                rb.active_apic.set(t.apic_id);
                Ok(())
            },
        )
        .unwrap_err();
        assert!(rb_err.contains("rollback could not be verified"));
        assert_eq!(rb.ratios.borrow()[&0], 0x0012_3535);
        assert_eq!(rb.ratios.borrow()[&8], 0x0000_3531);
    }

    #[test]
    fn erm4_gpu_limit_combines_baseline_delta_and_dynamic_boost() {
        use crate::eram::{ERM4_PHN16S_71_BASE as BASE, NoopAcpiTableProvider};

        let mut backend = FakeCpuBackend::new();
        for (i, &b) in b"Predator".iter().enumerate() {
            backend.bytes.insert(BASE + i as u64, b);
        }
        // Record layout: [P1, PM(PL1), PT(Tau), P2(PL2), DB(DynamicBoost), CT(Delta), CP]
        let rows: &[(u64, [u8; 7])] = &[
            (0xA0, [25, 45, 56, 140, 0, 0, 25]),  // Quiet:      DB=0,  CT=0
            (0xA8, [35, 65, 56, 140, 15, 0, 35]), // Balanced:   DB=15, CT=0
            (0xB0, [35, 75, 56, 140, 15, 15, 35]), // Perf:      DB=15, CT=15
            (0xB8, [35, 85, 56, 140, 15, 30, 35]), // Turbo:     DB=15, CT=30
            (0xC0, [20, 45, 56, 50, 0, 0, 25]),   // Eco:        DB=0,  CT=0
        ];
        for &(off, rec) in rows {
            for (i, &b) in rec.iter().enumerate() {
                backend.bytes.insert(BASE + off + i as u64, b);
            }
        }
        let mut erm4 = AcerErm4Table::new();
        let with_70 = DriverFactoryCalibration::read_erm4_modes(
            &backend,
            &NoopAcpiTableProvider,
            &mut erm4,
            Some(70),
            Some(true),
        )
        .unwrap()
        .unwrap();
        let by_name = |name: &str| {
            with_70
                .iter()
                .find(|m| m.mode_name == name)
                .unwrap()
                .clone()
        };
        assert_eq!(
            (
                by_name("Eco").gpu_delta_watts,
                by_name("Eco").gpu_dynamic_boost_watts,
                by_name("Eco").gpu_watts
            ),
            (Some(0), Some(0), Some(70))
        );
        assert_eq!(
            (
                by_name("Quiet").gpu_delta_watts,
                by_name("Quiet").gpu_dynamic_boost_watts,
                by_name("Quiet").gpu_watts
            ),
            (Some(0), Some(0), Some(70))
        );
        assert_eq!(
            (
                by_name("Balanced").gpu_delta_watts,
                by_name("Balanced").gpu_dynamic_boost_watts,
                by_name("Balanced").gpu_watts
            ),
            (Some(0), Some(15), Some(85))
        );
        assert_eq!(
            (
                by_name("Performance").gpu_delta_watts,
                by_name("Performance").gpu_dynamic_boost_watts,
                by_name("Performance").gpu_watts
            ),
            (Some(15), Some(15), Some(100))
        );
        assert_eq!(
            (
                by_name("Turbo").gpu_delta_watts,
                by_name("Turbo").gpu_dynamic_boost_watts,
                by_name("Turbo").gpu_watts
            ),
            (Some(30), Some(15), Some(115))
        );

        // Verify snapping (nearest 5 W) and Dynamic Boost clamping (0..=25 W) with Delta > 0.
        for (i, &b) in [35u8, 85, 56, 140, 40, 53, 35].iter().enumerate() {
            backend.bytes.insert(BASE + 0xB8 + i as u64, b);
        }
        let clamped = DriverFactoryCalibration::read_erm4_modes(
            &backend,
            &NoopAcpiTableProvider,
            &mut erm4,
            Some(85),
            None,
        )
        .unwrap()
        .unwrap();
        let turbo = clamped.iter().find(|m| m.mode_name == "Turbo").unwrap();
        assert_eq!(turbo.gpu_delta_watts, Some(55));
        assert_eq!(turbo.gpu_dynamic_boost_watts, Some(25));
        assert_eq!(turbo.gpu_watts, Some(85 + 55 + 25));

        // Verify rounding boundary down (12 -> 10, 52 -> 50) and missing baseline keeps gpu_watts None.
        for (i, &b) in [35u8, 85, 56, 140, 12, 52, 35].iter().enumerate() {
            backend.bytes.insert(BASE + 0xB8 + i as u64, b);
        }
        let no_base = DriverFactoryCalibration::read_erm4_modes(
            &backend,
            &NoopAcpiTableProvider,
            &mut erm4,
            None,
            None,
        )
        .unwrap()
        .unwrap();
        let turbo_nb = no_base.iter().find(|m| m.mode_name == "Turbo").unwrap();
        assert_eq!(turbo_nb.gpu_delta_watts, Some(50));
        assert_eq!(turbo_nb.gpu_dynamic_boost_watts, Some(10));
        assert_eq!(turbo_nb.gpu_watts, None);
    }
}
