namespace PreySense.Core.Configuration;

public sealed record CpuThermalLimitBaseline(string HardwareKey, int TjMaxCelsius, int OffsetCelsius);

public sealed record CpuThermalLimitSettings(
    bool Enabled = false,
    int? TargetCelsius = null,
    CpuThermalLimitBaseline? Baseline = null,
    bool RestorePending = false);
