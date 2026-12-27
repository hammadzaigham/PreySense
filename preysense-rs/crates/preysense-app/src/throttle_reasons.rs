//! Compact CPU (`IA32_PACKAGE_THERM_STATUS` 0x1B1) and GPU (NVML clocks-event)
//! throttle-reason labels matching `CpuThrottleReasonText.cs` and `GpuThrottleReasonText.cs`.
//! In `MetricsWindow`, unknown active flags collapse the row instead of claiming `None`/`Other`.

const CPU_REASONS: &[(u64, &str)] = &[
    (0x400, "Pwr"),
    (0x001, "Thrm"),
    (0x004, "PROCHOT"),
    (0x010, "Crit"),
    (0x040, "Thrm1"),
    (0x100, "Thrm2"),
];

const GPU_REASONS: &[(u64, &str)] = &[
    (0x004, "Pwr"),
    (0x020, "Thrm"),
    (0x040, "HWThrm"),
    (0x080, "Brake"),
    (0x200, "Board"),
    (0x400, "VRel"),
    (0x008, "HWSlw"),
    (0x002, "Clock"),
    (0x010, "Sync"),
    (0x100, "Disp"),
    (0x001, "Idle"),
];

fn format_mask(mask: Option<u64>, table: &[(u64, &str)]) -> String {
    let Some(m) = mask else {
        return "-".to_string();
    };
    if m == 0 {
        return "None".to_string();
    }
    let mut labels = Vec::new();
    let mut remaining = m;
    for &(bit, label) in table {
        if (remaining & bit) == 0 {
            continue;
        }
        labels.push(label);
        remaining &= !bit;
    }
    if remaining != 0 {
        labels.push("Other");
    }
    labels.join("/")
}

pub fn format_cpu_throttle_reason(mask: Option<u64>) -> String {
    format_mask(mask, CPU_REASONS)
}

pub fn format_gpu_throttle_reason(mask: Option<u64>) -> String {
    format_mask(mask, GPU_REASONS)
}

/// Returns `true` when unknown active bits are present (MetricsWindow collapses the row).
pub fn has_unknown_cpu_throttle_bits(mask: u64) -> bool {
    let known: u64 = CPU_REASONS.iter().fold(0, |acc, (b, _)| acc | b);
    (mask & !known) != 0
}

/// Returns `true` when unknown active bits are present (MetricsWindow collapses the row).
pub fn has_unknown_gpu_throttle_bits(mask: u64) -> bool {
    let known: u64 = GPU_REASONS.iter().fold(0, |acc, (b, _)| acc | b);
    (mask & !known) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_known_and_unknown_throttle_masks() {
        assert_eq!(format_cpu_throttle_reason(None), "-");
        assert_eq!(format_cpu_throttle_reason(Some(0)), "None");
        assert_eq!(format_cpu_throttle_reason(Some(0x401)), "Pwr/Thrm");
        assert_eq!(format_cpu_throttle_reason(Some(0x8000)), "Other");
        assert!(has_unknown_cpu_throttle_bits(0x8000));

        assert_eq!(format_gpu_throttle_reason(Some(0x024)), "Pwr/Thrm");
        assert_eq!(format_gpu_throttle_reason(Some(0x10000)), "Other");
        assert!(has_unknown_gpu_throttle_bits(0x10000));
    }
}
