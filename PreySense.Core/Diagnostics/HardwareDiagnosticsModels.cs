using PreySense.Core.Services;

namespace PreySense.Core.Diagnostics;

public enum DiagnosticCapabilityStatus
{
    Supported,
    Unsupported,
    Unavailable,
    Unknown
}

public sealed record DiagnosticCapabilityItem(
    string Key,
    DiagnosticCapabilityStatus Status,
    string? Details = null);

public sealed record CpuPowerDiagnosticsSection(
    int? ConfiguredPl1Watts = null,
    int? ConfiguredPl2Watts = null,
    int? ConfiguredTauSeconds = null,
    double? EcRequestedPl1Watts = null,
    double? EcRequestedPl2Watts = null,
    int? EnforcedPl1Watts = null,
    int? EnforcedPl2Watts = null,
    string? CpuBoostPolicy = null,
    string? SupportedPl1Range = null,
    string? SupportedPl2Range = null,
    string? SupportedTauRange = null,
    string? FactoryModeLimitsSummary = null,
    string? AvailableInterfaces = null);

public sealed record GpuDisplayDiagnosticsSection(
    string? CurrentGpuMode = null,
    string? AvailableModes = null,
    string? GpuPowerRange = null,
    int? FactoryGpuPowerLimitWatts = null,
    int? ConfiguredGpuPowerLimitWatts = null,
    int? EnforcedGpuPowerLimitWatts = null,
    string? VbiosVersion = null,
    string? DdsCapability = null,
    string? BiosMuxCapability = null,
    bool? EcVgafDgpuActive = null,
    string? DisplayPanel = null,
    string? SupportedRefreshRates = null);

public sealed record FansThermalDiagnosticsSection(
    string? FanControlBackend = null,
    string? FactoryReferenceSource = null,
    string? CoolingVariant = null,
    string? VariantDetectionSource = null,
    int? FactoryMaxCpuRpm = null,
    int? FactoryMaxGpuRpm = null,
    int? MeasuredMaxCpuRpm = null,
    int? MeasuredMaxGpuRpm = null,
    int? ActiveFanStage = null,
    int? StageTargetCpuRpm = null,
    int? StageTargetGpuRpm = null,
    string? SupportedFanModes = null,
    string? CoolBoostStatus = null,
    string? LiveFanTableValidationStatus = null,
    string? VerifiedTemperaturesSummary = null);

public sealed record BatteryAcDiagnosticsSection(
    int? DetectedAdapterWatts = null,
    int? ConfiguredAdapterLimitWatts = null,
    bool? HybridPowerThrottled = null,
    int? BatteryChargeLimitPercent = null,
    int? DesignCapacityMwh = null,
    int? FullChargeCapacityMwh = null,
    double? BatteryHealthPercent = null,
    double? BatteryTemperatureC = null,
    int? BatteryVoltageMv = null,
    int? BatteryCurrentMa = null,
    IReadOnlyList<int>? CellVoltagesMv = null,
    int? CycleCount = null);

public sealed record LightingEcDiagnosticsSection(
    string? EcChipId = null,
    string? EcFirmwareVersion = null,
    string? EcAccessMechanism = null,
    bool? UmasFlag = null,
    IReadOnlyList<string>? LightingDevices = null,
    string? SupportedTransports = null,
    int? EcReportedBrightness = null,
    int? ConfiguredRgbBrightness = null,
    int? BacklightTimeoutSeconds = null,
    string? BrightnessSyncStatus = null,
    int? EcBrightnessStep = null,
    int? EcPwmBrightness = null,
    bool? EcBacklightEnabled = null,
    bool? EcBacklightActive = null,
    int? EcTimeoutSeconds = null,
    int? EcRemainingCountdownSeconds = null,
    bool? EcWakeReloadFlag = null);

public sealed record HardwareDiagnosticsReport(
    string Manufacturer,
    string Model,
    string BiosVersion,
    string WindowsVersion,
    string PreySenseVersion,
    string CommitRevision,
    string CpuModel,
    IReadOnlyList<string> GpuModels,
    string DriverStatus,
    IReadOnlyList<string> SupportedPerformanceModes,
    IReadOnlyList<DiagnosticCapabilityItem> Capabilities,
    IReadOnlyList<string> Failures,
    DateTimeOffset GeneratedAtUtc,
    string Motherboard = "Unknown",
    string Sku = "Unknown",
    string EcFirmwareVersion = "Unknown",
    CpuPowerDiagnosticsSection? CpuPower = null,
    GpuDisplayDiagnosticsSection? GpuDisplay = null,
    FansThermalDiagnosticsSection? FansThermal = null,
    BatteryAcDiagnosticsSection? BatteryAc = null,
    LightingEcDiagnosticsSection? LightingEc = null);

public sealed class DiagnosticHardwareContext
{
    public bool? IsHardwareTuningEnabled { get; init; }
    public int? ConfiguredPl1Watts { get; init; }
    public int? ConfiguredPl2Watts { get; init; }
    public int? ConfiguredTauSeconds { get; init; }
    public string? SupportedPl1Range { get; init; }
    public string? SupportedPl2Range { get; init; }
    public string? SupportedTauRange { get; init; }
    public string? FactoryModeLimitsSummary { get; init; }

    public bool? IsAdapterPowerLimitAvailable { get; init; }
    public int? ConfiguredAdapterLimitWatts { get; init; }
    public bool? IsModeGpuPowerTuningAvailable { get; init; }
    public string? GpuPowerCapSummary { get; init; }
    public int? FactoryGpuPowerLimitWatts { get; init; }
    public int? ConfiguredGpuPowerLimitWatts { get; init; }
    public int? EnforcedGpuPowerLimitWatts { get; init; }

    public bool? IsBiosDiscreteGpuActive { get; init; }
    public int? ActiveGpuMuxMode { get; init; }
    public string? GpuMuxModeName { get; init; }
    public string? AvailableGpuModesSummary { get; init; }
    public bool? NvidiaDisplayDisabled { get; init; }
    public bool? IsDdsAvailable { get; init; }
    public bool IsGpuDetectionPending { get; init; }
    public bool? IsDdsHardwareSupported { get; init; }
    public bool? IsBiosMuxHardwareSupported { get; init; }
    public string? GpuDiagnosticsSummary { get; init; }

    public bool? IsRgbAvailable { get; init; }
    public CapabilitySupportState? KeyboardLightingCapabilityState { get; init; }
    public IReadOnlyList<string>? LightingDeviceSummaries { get; init; }
    public string? LightingTransportsSummary { get; init; }
    public int? ConfiguredRgbBrightness { get; init; }
    public int? BacklightTimeoutSeconds { get; init; }
    public int? EcReportedKeyboardBrightness { get; init; }
    public bool? EcKeyboardBacklightEnabled { get; init; }

    public string? FanControlStateSummary { get; init; }
    public string? FanControlDetailsSummary { get; init; }
    public string? FanControlBackend { get; init; }
    public string? FanFactoryReferenceSource { get; init; }
    public string? FanCoolingVariant { get; init; }
    public string? FanVariantDetectionSource { get; init; }
    public int? FanFactoryMaxCpuRpm { get; init; }
    public int? FanFactoryMaxGpuRpm { get; init; }
    public int? FanMeasuredMaxCpuRpm { get; init; }
    public int? FanMeasuredMaxGpuRpm { get; init; }
    public int? FanStageTargetCpuRpm { get; init; }
    public int? FanStageTargetGpuRpm { get; init; }
    public string? SupportedFanModes { get; init; }
    public bool? CoolBoostSupported { get; init; }
    public bool? CoolBoostEnabled { get; init; }
    public string? LiveFanTableValidationStatus { get; init; }
    public int? CpuTemperatureC { get; init; }
    public int? GpuTemperatureC { get; init; }

    public IReadOnlyList<string>? SupportedPerformanceModes { get; init; }
    public string? RecentDiagnosticMessage { get; init; }
    public bool IsMockHardware { get; init; }
}
