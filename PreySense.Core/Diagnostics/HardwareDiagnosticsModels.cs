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
    DateTimeOffset GeneratedAtUtc);

public sealed class DiagnosticHardwareContext
{
    public bool? IsHardwareTuningEnabled { get; init; }
    public bool? IsAdapterPowerLimitAvailable { get; init; }
    public bool? IsModeGpuPowerTuningAvailable { get; init; }
    public string? GpuPowerCapSummary { get; init; }
    public bool? IsBiosDiscreteGpuActive { get; init; }
    public int? ActiveGpuMuxMode { get; init; }
    public string? GpuMuxModeName { get; init; }
    public bool? NvidiaDisplayDisabled { get; init; }
    public bool? IsDdsAvailable { get; init; }
    public bool IsGpuDetectionPending { get; init; }
    public bool? IsDdsHardwareSupported { get; init; }
    public bool? IsBiosMuxHardwareSupported { get; init; }
    public string? GpuDiagnosticsSummary { get; init; }
    public bool? IsRgbAvailable { get; init; }
    public CapabilitySupportState? KeyboardLightingCapabilityState { get; init; }
    public IReadOnlyList<string>? LightingDeviceSummaries { get; init; }
    public string? FanControlStateSummary { get; init; }
    public string? FanControlDetailsSummary { get; init; }
    public IReadOnlyList<string>? SupportedPerformanceModes { get; init; }
    public string? RecentDiagnosticMessage { get; init; }
    public bool IsMockHardware { get; init; }
}
