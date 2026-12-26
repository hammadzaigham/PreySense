using PreySense.Core.Hardware;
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
    string? Details = null)
{
    public RuntimeCapabilityState RuntimeState => Status.ToRuntimeState();
}

public sealed record FactoryModePowerLimit(string Mode, int? Pl1Watts, int? Pl2Watts);

public sealed record CpuPowerDiagnosticsSection(
    int? ConfiguredPl1Watts = null,
    int? ConfiguredPl2Watts = null,
    int? ConfiguredTauSeconds = null,
    double? EcRequestedPl1Watts = null,
    double? EcRequestedPl2Watts = null,
    int? MsrPl1Watts = null,
    int? MsrPl2Watts = null,
    bool? MsrLocked = null,
    int? MmioPl1Watts = null,
    int? MmioPl2Watts = null,
    bool? MmioLocked = null,
    string? CpuBoostPolicy = null,
    string? SoftwarePl1Range = null,
    string? SoftwarePl2Range = null,
    string? SoftwareTauRange = null,
    IReadOnlyList<FactoryModePowerLimit>? FactoryModeLimits = null,
    string? FactoryModeLimitSource = null,
    string? AvailableInterfaces = null,
    double? MsrTauSeconds = null,
    double? MmioTauSeconds = null,
    bool? MsrPl1Enabled = null,
    bool? MsrPl2Enabled = null,
    bool? MmioPl1Enabled = null,
    bool? MmioPl2Enabled = null,
    ushort? EcRequestedPl1Raw = null,
    ushort? EcRequestedPl2Raw = null,
    EramPowerReadingStatus EcRequestedPl1Status = EramPowerReadingStatus.Unavailable,
    EramPowerReadingStatus EcRequestedPl2Status = EramPowerReadingStatus.Unavailable)
{
    // Backward-compatible aliases for existing consumers/tests.
    public int? EnforcedPl1Watts => MsrPl1Watts;
    public int? EnforcedPl2Watts => MsrPl2Watts;
    public string? SupportedPl1Range => SoftwarePl1Range;
    public string? SupportedPl2Range => SoftwarePl2Range;
    public string? SupportedTauRange => SoftwareTauRange;
}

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
    string? CurrentRefreshRate = null,
    string? SupportedRefreshRates = null,
    int? VbiosDefaultPowerLimitWatts = null,
    string? GpuPowerRangeStatus = null);

public sealed record FansThermalDiagnosticsSection(
    string? FanControlBackend = null,
    string? FactoryReferenceSource = null,
    string? CoolingVariant = null,
    string? CoolingVariantRawDetails = null,
    int? FactoryMaxCpuRpm = null,
    int? FactoryMaxGpuRpm = null,
    int? MeasuredMaxCpuRpm = null,
    int? MeasuredMaxGpuRpm = null,
    int? ActiveFanStage = null,
    int? CurrentCpuRpm = null,
    int? CurrentGpuRpm = null,
    int? StageTargetCpuRpm = null,
    int? StageTargetGpuRpm = null,
    string? SupportedFanModes = null,
    string? CoolBoostStatus = null,
    string? LiveTableSourceStatus = null,
    string? NativeFanControlStatus = null,
    string? VerifiedTemperaturesSummary = null,
    int? RequestedCpuRpm = null,
    int? RequestedGpuRpm = null,
    string? TelemetryBackend = null,
    string? ConfiguredFanBackend = null,
    int? CoolingVariantBit = null,
    PreySense.Mode.FanVariantSource CoolingVariantSource = PreySense.Mode.FanVariantSource.None)
{
    public string? MacanLiveTable { get; init; }
    public int? VerifiedCpuTemperatureC { get; init; }
    public int? VerifiedGpuTemperatureC { get; init; }
}

public sealed record BatteryAcDiagnosticsSection(
    int? FactoryAdapterWatts = null,
    int? ConfiguredAdapterLimitWatts = null,
    byte? RawActpCode = null,
    int? EcActpPowerClassWatts = null,
    int? FirmwareCalculatedAdapterWatts = null,
    int? ChargerInputCurrentRegister = null,
    int? PlatformPeciLimit08C2Raw = null,
    int? PlatformPeciLimit08C4Raw = null,
    int? PlatformPeciLimit08C6Raw = null,
    int? HybridPeciLimit05A4Raw = null,
    int? HostMsr65cPl1Watts = null,
    int? HostMsr65cPl2Watts = null,
    bool? HostMsr65cLocked = null,
    bool? HybridPowerThrottled = null,
    int? BatteryChargeLimitPercent = null,
    int? DesignCapacityMwh = null,
    int? FullChargeCapacityMwh = null,
    double? BatteryHealthPercent = null,
    double? BatteryTemperatureC = null,
    int? BatteryVoltageMv = null,
    int? BatteryCurrentMa = null,
    IReadOnlyList<int>? CellVoltagesMv = null,
    int? CellVoltageDifferenceMv = null,
    int? CycleCount = null,
    string? ActivePowerInlet = null,
    string? UsbCContractSummary = null,
    bool? BarrelAdapterPresetWritable = null,
    string? BarrelAdapterPresetStatus = null,
    double? EcRequestedPl1Watts = null,
    double? EcRequestedPl2Watts = null,
    ushort? EcRequestedPl1Raw = null,
    ushort? EcRequestedPl2Raw = null,
    EramPowerReadingStatus EcRequestedPl1Status = EramPowerReadingStatus.Unavailable,
    EramPowerReadingStatus EcRequestedPl2Status = EramPowerReadingStatus.Unavailable);

public sealed record LightingEcDiagnosticsSection(
    string? EcChipId = null,
    string? EcFirmwareVersion = null,
    string? EcAccessMechanism = null,
    bool? UmasFlag = null,
    IReadOnlyList<string>? LightingDevices = null,
    string? SupportedTransports = null,
    int? EcReportedBrightness = null,
    int? ConfiguredRgbBrightness = null,
    string? BrightnessSourceLabel = null,
    int? BacklightTimeoutSeconds = null,
    string? BrightnessSyncStatus = null,
    int? EcBrightnessStep = null,
    int? EcPwmBrightness = null,
    bool? EcBacklightEnabled = null,
    bool? EcBacklightActive = null,
    int? EcTimeoutSeconds = null,
    int? EcRemainingCountdownSeconds = null,
    bool? EcWakeReloadFlag = null,
    string? BacklightTimeoutOwner = null,
    string? EcCompatibilityProfile = null);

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
    string EcFirmwareVersion = "Unknown",
    string ActivePerformanceMode = "Unknown",
    string PowerSource = "Unknown",
    IReadOnlyList<string>? RuntimeWarnings = null,
    CpuPowerDiagnosticsSection? CpuPower = null,
    GpuDisplayDiagnosticsSection? GpuDisplay = null,
    FansThermalDiagnosticsSection? FansThermal = null,
    BatteryAcDiagnosticsSection? BatteryAc = null,
    LightingEcDiagnosticsSection? LightingEc = null,
    string? TelemetryBackend = null,
    string? EcCompatibilityProfile = null);

public sealed class DiagnosticHardwareContext
{
    public bool? IsHardwareTuningEnabled { get; init; }
    public string? ActivePerformanceMode { get; init; }
    public string? PowerSource { get; init; }
    public int? ConfiguredPl1Watts { get; init; }
    public int? ConfiguredPl2Watts { get; init; }
    public int? ConfiguredTauSeconds { get; init; }
    public string? SupportedPl1Range { get; init; }
    public string? SupportedPl2Range { get; init; }
    public string? SupportedTauRange { get; init; }
    public IReadOnlyList<FactoryModePowerLimit>? FactoryModeLimits { get; init; }
    public string? FactoryModeLimitSource { get; init; }

    public bool? IsAdapterPowerLimitAvailable { get; init; }
    public int? ConfiguredAdapterLimitWatts { get; init; }
    public bool? IsModeGpuPowerTuningAvailable { get; init; }
    public string? GpuPowerCapSummary { get; init; }
    public string? GpuPowerCapUnavailableReason { get; init; }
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
    public string? BrightnessSourceLabel { get; init; }
    public bool? UsesEcBacklightBrightness { get; init; }
    public int? BacklightTimeoutSeconds { get; init; }
    public string? BacklightTimeoutOwner { get; init; }
    public string? EcCompatibilityProfile { get; init; }

    public string? FanControlStateSummary { get; init; }
    public string? FanControlDetailsSummary { get; init; }
    public string? FanControlBackend { get; init; }
    public string? ConfiguredFanBackend { get; init; }
    public string? FanFactoryReferenceSource { get; init; }
    public int? FanCoolingVariantBit { get; init; }
    public PreySense.Mode.FanVariantSource FanCoolingVariantSource { get; init; }
    public string? FanVariantDetectionSource { get; init; }
    public int? FanFactoryMaxCpuRpm { get; init; }
    public int? FanFactoryMaxGpuRpm { get; init; }
    public int? FanMeasuredMaxCpuRpm { get; init; }
    public int? FanMeasuredMaxGpuRpm { get; init; }
    public string? SupportedFanModes { get; init; }
    public bool? CoolBoostSupported { get; init; }
    public bool? CoolBoostEnabled { get; init; }
    public PreySense.Mode.FactoryFanTable? BundledFanTable { get; init; }
    public PreySense.Mode.FactoryFanTable? LiveFanTable { get; init; }
    public int? FanAppliedCpuPercent { get; init; }
    public int? FanAppliedGpuPercent { get; init; }
    public bool NativeFanTableActive { get; init; }
    public bool? NativeFanTableSupported { get; init; }
    public int? CpuTemperatureC { get; init; }
    public int? GpuTemperatureC { get; init; }

    public IReadOnlyList<string>? SupportedPerformanceModes { get; init; }
    public string? RecentDiagnosticMessage { get; init; }
    public bool IsMockHardware { get; init; }
}
