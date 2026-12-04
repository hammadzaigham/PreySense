namespace PreySense.Mode;

/// <summary>
/// Authoritative custom-fan capability contract for Core and the frontend.
/// Factory curves are informational references when <see cref="HasCompleteControl"/> is true;
/// they are not hard RPM floors. Physical Max RPM, temperature encoding limits, and immutable
/// Stage 11 max-speed protection remain enforced regardless.
/// </summary>
public readonly record struct FanControlAuthority(
    bool HasCompleteControl,
    bool AbsoluteRpmSupported,
    bool BelowFactorySupported,
    bool ZeroRpmSupported,
    bool FirmwareTableSupported,
    bool HybridAbsoluteSoftwareSupported,
    int SelectableMinCpuRpm,
    int SelectableMaxCpuRpm,
    int SelectableMinGpuRpm,
    int SelectableMaxGpuRpm,
    int? MinContinuousCpuRpm,
    int? MinContinuousGpuRpm,
    string Source)
{
    /// <summary>
    /// UI should treat factory curves as dashed references only and allow editing the full
    /// selectable range when this is true. When false, retain factory-headroom / envelope semantics.
    /// </summary>
    public bool RestrictToFactoryEnvelope => !HasCompleteControl;

    private FanHardwareCapabilities? Capabilities { get; init; }
    public int SelectableMinRpm(bool gpu) => gpu ? SelectableMinGpuRpm : SelectableMinCpuRpm;
    public int SelectableNativeMinRpm(bool gpu) => Capabilities?.SelectableNativeMinRpm(gpu) ?? 0;
    public int SelectableMaxRpm(bool gpu) => gpu ? SelectableMaxGpuRpm : SelectableMaxCpuRpm;

    public static FanControlAuthority None { get; } = new(
        HasCompleteControl: false,
        AbsoluteRpmSupported: false,
        BelowFactorySupported: false,
        ZeroRpmSupported: false,
        FirmwareTableSupported: false,
        HybridAbsoluteSoftwareSupported: false,
        SelectableMinCpuRpm: 0,
        SelectableMaxCpuRpm: 0,
        SelectableMinGpuRpm: 0,
        SelectableMaxGpuRpm: 0,
        MinContinuousCpuRpm: null,
        MinContinuousGpuRpm: null,
        Source: "Unverified");

    public static FanControlAuthority FromCapabilities(FanHardwareCapabilities? caps)
    {
        if (caps is null)
            return None;

        bool complete = caps.HasCompleteCustomControlAuthority;
        return new(
            HasCompleteControl: complete,
            AbsoluteRpmSupported: caps.AbsoluteRpmSupported,
            BelowFactorySupported: caps.BelowFactorySupported,
            ZeroRpmSupported: caps.ZeroRpmSupported,
            FirmwareTableSupported: caps.FirmwareTableSupported,
            HybridAbsoluteSoftwareSupported: caps.HybridAbsoluteSoftwareSupported,
            SelectableMinCpuRpm: caps.SelectableMinRpm(gpu: false),
            SelectableMaxCpuRpm: caps.SelectableMaxRpm(gpu: false),
            SelectableMinGpuRpm: caps.SelectableMinRpm(gpu: true),
            SelectableMaxGpuRpm: caps.SelectableMaxRpm(gpu: true),
            MinContinuousCpuRpm: caps.MinContinuousCpuRpm,
            MinContinuousGpuRpm: caps.MinContinuousGpuRpm,
            Source: string.IsNullOrWhiteSpace(caps.Model)
                ? "Verified capabilities"
                : $"{caps.Model} EC {caps.EcVersion}")
        { Capabilities = caps };
    }

    public static FanControlAuthority Resolve(FanReferenceIdentity? identity, FactoryFanTable? table = null)
    {
        var caps = FanHardwareCapabilities.TryGetVerified(identity);
        if (caps is null)
            return None;
        if (table is not null)
            caps = caps.ForFactoryTable(table);
        return FromCapabilities(caps);
    }
}
