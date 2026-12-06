namespace PreySense.Mode;

public enum FanControllerState
{
    Inactive,
    FirmwareAuto,
    HardwareMax,
    Settling,
    Following,
    WaitingForCpuTemperature,
    WriteFailed
}

/// <summary>
/// Software controller state and resolved hardware fan capabilities.
/// Requests are WMI-reported successful commands, not measured PWM, EC ownership,
/// or proof the firmware accepted the transaction.
/// </summary>
public sealed record FanControlDiagnostics(
    FanControllerState State,
    byte? PowerMode,
    int? CpuRequestPercent,
    int? GpuRequestPercent,
    int? CpuStage,
    int? GpuStage,
    int? CpuPendingStage,
    int? GpuPendingStage)
{
    public FanControlBackend Backend { get; init; } = FanControlBackend.PercentageBoost;
    public string SupportedMechanisms { get; init; } = "Percentage Boost";
    public string FactoryReferenceSource { get; init; } = "Unavailable";
    public string DetectedModel { get; init; } = "Unknown";
    public string DetectedBiosVersion { get; init; } = "Unknown";
    public string DetectedEcVersion { get; init; } = "Unknown";
    public string TableVariant { get; init; } = "Unknown";
    public int? FirmwareMaxCpuRpm { get; init; }
    public int? FirmwareMaxGpuRpm { get; init; }
    public int? MeasuredMaxCpuRpm { get; init; }
    public int? MeasuredMaxGpuRpm { get; init; }
    public string CalibrationStatus { get; init; } = "Not measured";
    public bool RpmEditorAvailable { get; init; }
    public bool CoolBoostSupported { get; init; }
    public bool? CoolBoostEnabled { get; init; }
    public bool NativeFanTableSupported { get; init; }
    /// <summary>User-facing Firmware table backend (persisted as NativeEc).</summary>
    public bool FirmwareTableSupported => NativeFanTableSupported;
    public bool ZeroRpmSupported { get; init; }
    public bool FactoryCpuLeadInZero { get; init; }
    public bool FactoryGpuLeadInZero { get; init; }
    public bool NativeCpuZeroRpm { get; init; }
    public bool NativeGpuZeroRpm { get; init; }
    public bool SoftwareCpuZeroRpm { get; init; }
    public bool SoftwareGpuZeroRpm { get; init; }
    public int? QualifiedNonZeroCpuFloorRpm { get; init; }
    public int? QualifiedNonZeroGpuFloorRpm { get; init; }
    public bool BelowFactorySupported { get; init; }
    public bool AbsoluteRpmSupported { get; init; }
    public bool HybridAbsoluteSoftwareSupported { get; init; }
    public bool NativeTableSoftwareSupported { get; init; }
    /// <summary>
    /// Complete custom-curve authority (absolute RPM + programming path).
    /// When true, factory curves are informational only — see <see cref="FanControlAuthority"/>.
    /// </summary>
    public bool HasCompleteCustomControlAuthority =>
        AbsoluteRpmSupported &&
        (FirmwareTableSupported || HybridAbsoluteSoftwareSupported || NativeTableSoftwareSupported);
    public int? MinContinuousCpuRpm { get; init; }
    public int? MinContinuousGpuRpm { get; init; }
    public int SelectableMinCpuRpm { get; init; }
    public int SelectableMinGpuRpm { get; init; }
    public string ActiveBoostTransport { get; init; } = "WMI Boost";
    public bool LiveTableMatchesFactory { get; init; } = true;
    public string NativeRestorationStatus { get; init; } = "Not modified";
    public string FirmwareCapabilityNotes { get; init; } = "";
}
