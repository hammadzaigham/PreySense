namespace PreySense.Mode;

/// <summary>
/// Verified fan-control capabilities for a specific model/EC image.
/// PreySense exposes these limits to editors and diagnostics; it does not enforce
/// factory curves as mandatory floors when absolute RPM control is available.
/// Resolve the frontend contract through <see cref="FanControlAuthority.FromCapabilities"/>.
/// </summary>
public sealed record FanHardwareCapabilities
{
    public const string Phn16s71Model = "Predator PHN16S-71";
    public const string Phn16s71EcVersion = "1.08";
    public const string Phn1671Model = "Predator PHN16-71";
    public const string Phn1671EcVersion = "1.05";

    /// <summary>PHN16-71 ZGRJ EC 1.05 live research (Issue #91, 2026-12-03).</summary>
    public static FanHardwareCapabilities Phn1671Ec105 { get; } = new()
    {
        Model = Phn1671Model,
        EcVersion = Phn1671EcVersion,
        MaxCpuRpm = CompassFanReference.MaxDefensibleCpuRpm,
        MaxGpuRpm = CompassFanReference.MaxDefensibleGpuRpm,
        NativeCpuZeroRpm = true,
        NativeGpuZeroRpm = true,
        SoftwareCpuZeroRpm = true,
        SoftwareGpuZeroRpm = true,
        FactoryCpuLeadInZero = true,
        BelowFactorySupported = true,
        AbsoluteRpmSupported = true,
        HybridAbsoluteSoftwareSupported = false,
        NativeTableSoftwareSupported = true,
        FirmwareTableSupported = true,
        DirectEcBoostSupported = false,
        Notes =
            "ZGRJ 11-stage (0..10) 10-byte native EC fan table at 0x0800..0x086D (132-byte snapshot preserves 22 trailing bytes). " +
            "Independent CPU/GPU stage indices, big-endian 16-bit RPM targets, no ZBJ-KQ filter flag, no Stage 11 custom ceiling. " +
            "Stage 0 factory CPU target is 0 RPM; continuous zero-RPM stop/restart on both fans remains unverified."
    };

    /// <summary>PHN16S-71 ZBJ-KQ EC 1.08 live research (2026-12-01).</summary>
    public static FanHardwareCapabilities Phn16s71Ec108 { get; } = new()
    {
        Model = Phn16s71Model,
        EcVersion = Phn16s71EcVersion,
        MaxCpuRpm = 6800,
        MaxGpuRpm = 6400,
        MinContinuousCpuRpm = 1980,
        MinContinuousGpuRpm = 1330,
        FactoryCpuLeadInZero = true,
        FactoryGpuLeadInZero = true,
        NativeCpuZeroRpm = true,
        NativeGpuZeroRpm = true,
        SoftwareCpuZeroRpm = true,
        SoftwareGpuZeroRpm = true,
        BelowFactorySupported = true,
        AbsoluteRpmSupported = true,
        HybridAbsoluteSoftwareSupported = true,
        FirmwareTableSupported = true,
        DirectEcBoostSupported = true,
        EcGpuTempTelemetryQualified = true,
        ObservedZeroStopMs = 2200,
        ObservedRestartMs = 6400,
        ObservedStartupRpm = 465,
        DirectEcBoostLatencyMs = 0.03,
        WmiBoostLatencyMs = 32.6,
        Notes =
            "Absolute RPM accurate ~1600–3000 under idle; higher targets may not fully reach Max without load. " +
            "Sub-minimum non-zero requests may undershoot. Zero-RPM stop/restart verified. " +
            "Stage 11 max-speed slot remains immutable under Firmware/Software hybrid ownership."
    };

    /// <summary>PHN16-73 Macan_ARX EC 1.08 physically verified (Issue #97).</summary>
    public static FanHardwareCapabilities Phn1673Ec108 { get; } = new()
    {
        Model = "Predator PHN16-73",
        EcVersion = "1.08",
        MaxCpuRpm = 6400,
        MaxGpuRpm = 6150,
        FactoryCpuLeadInZero = true,
        FactoryGpuLeadInZero = true,
        NativeCpuZeroRpm = true,
        NativeGpuZeroRpm = true,
        SoftwareCpuZeroRpm = true,
        SoftwareGpuZeroRpm = true,
        BelowFactorySupported = true,
        AbsoluteRpmSupported = true,
        HybridAbsoluteSoftwareSupported = true,
        FirmwareTableSupported = true,
        DirectEcBoostSupported = true,
        DirectEcBoostLatencyMs = 0.03,
        WmiBoostLatencyMs = 15.75,
        Notes =
            "Macan_ARX 12-stage coupled native EC fan table (0x0800..0x0883, 4 cooling groups) and direct EFN1/EFN2 boost. " +
            "Group ceilings are resolved dynamically from the active factory table."
    };

    public static FanHardwareCapabilities Ph1673Ec105 { get; } = new()
    {
        Model = "Predator PH16-73",
        EcVersion = "1.05",
        MaxCpuRpm = ZpcFanReference.VerifiedTerminalCpuRpm,
        MaxGpuRpm = ZpcFanReference.VerifiedTerminalGpuRpm,
        FactoryCpuLeadInZero = true,
        FactoryGpuLeadInZero = true,
        NativeCpuZeroRpm = true,
        NativeGpuZeroRpm = true,
        SoftwareCpuZeroRpm = true,
        SoftwareGpuZeroRpm = true,
        BelowFactorySupported = true,
        AbsoluteRpmSupported = true,
        NativeTableSoftwareSupported = true,
        FirmwareTableSupported = true,
        Notes = "Firmware-derived zero targets use the EC stop and restart paths. Cold restart and running minimum remain physically unverified."
    };

    public static FanHardwareCapabilities DiscoveryEc106 { get; } = new()
    {
        Model = "Predator PH16-71",
        EcVersion = "1.06",
        MaxCpuRpm = DiscoveryFanReference.MaxCpuRpm,
        MaxGpuRpm = DiscoveryFanReference.MaxGpuRpm,
        FactoryCpuLeadInZero = true,
        FactoryGpuLeadInZero = true,
        NativeCpuZeroRpm = true,
        NativeGpuZeroRpm = true,
        SoftwareCpuZeroRpm = true,
        SoftwareGpuZeroRpm = true,
        BelowFactorySupported = true,
        AbsoluteRpmSupported = true,
        NativeTableSoftwareSupported = true,
        FirmwareTableSupported = true,
        Notes = "Firmware-derived 12 x 10 native table with a common thermal stage and separate RPM words. Runtime factory match required; physical response and restoration not yet tested."
    };

    public string Model { get; init; } = "";
    public string EcVersion { get; init; } = "";
    public int MaxCpuRpm { get; init; }
    public int MaxGpuRpm { get; init; }
    public int? MinContinuousCpuRpm { get; init; }
    public int? MinContinuousGpuRpm { get; init; }
    public bool FactoryCpuLeadInZero { get; init; }
    public bool FactoryGpuLeadInZero { get; init; }
    public bool NativeCpuZeroRpm { get; init; }
    public bool NativeGpuZeroRpm { get; init; }
    public bool SoftwareCpuZeroRpm { get; init; }
    public bool SoftwareGpuZeroRpm { get; init; }
    public int QualifiedNonZeroCpuFloorRpm { get; init; }
    public int QualifiedNonZeroGpuFloorRpm { get; init; }
    public bool ZeroRpmSupported => SoftwareCpuZeroRpm && SoftwareGpuZeroRpm;
    public bool BelowFactorySupported { get; init; }
    public bool AbsoluteRpmSupported { get; init; }
    public bool HybridAbsoluteSoftwareSupported { get; init; }
    public bool NativeTableSoftwareSupported { get; init; }
    public bool FirmwareTableSupported { get; init; }
    public bool DirectEcBoostSupported { get; init; }
    /// <summary>
    /// True when the model's EC ERAM GTMP/VGAF registers are physically verified for both
    /// active and asleep dGPU states on the temperature-first GPU telemetry path.
    /// </summary>
    public bool EcGpuTempTelemetryQualified { get; init; }
    public int? ObservedZeroStopMs { get; init; }
    public int? ObservedRestartMs { get; init; }
    public int? ObservedStartupRpm { get; init; }
    public double? DirectEcBoostLatencyMs { get; init; }
    public double? WmiBoostLatencyMs { get; init; }
    public string Notes { get; init; } = "";

    /// <summary>
    /// Complete custom-curve authority: absolute RPM, below-factory (incl. zero when supported),
    /// and at least one programming path. Factory ladders are references only.
    /// </summary>
    public bool HasCompleteCustomControlAuthority =>
        AbsoluteRpmSupported &&
        BelowFactorySupported &&
        (FirmwareTableSupported || HybridAbsoluteSoftwareSupported || NativeTableSoftwareSupported);

    public FanControlAuthority ToAuthority() => FanControlAuthority.FromCapabilities(this);

    public static FanHardwareCapabilities? TryGetVerified(FanReferenceIdentity? identity)
    {
        if (identity?.Model is null || identity.EcVersion is null)
            return null;
        if (identity.Model.Contains("PHN16S-71", StringComparison.OrdinalIgnoreCase) &&
            identity.EcVersion.Trim().Equals(Phn16s71EcVersion, StringComparison.Ordinal))
            return Phn16s71Ec108;
        if (MacanFanReference.Matches(identity))
            return Phn1673Ec108;
        if (CompassFanReference.Matches(identity))
            return Phn1671Ec105;
        if (DiscoveryFanReference.Matches(identity)) return DiscoveryEc106;
        return ZpcFanReference.Matches(identity) ? Ph1673Ec105 : null;
    }

    public bool HasFactoryLeadInZero(bool gpu) => gpu ? FactoryGpuLeadInZero : FactoryCpuLeadInZero;
    public bool SupportsNativeZeroRpm(bool gpu) => gpu ? NativeGpuZeroRpm : NativeCpuZeroRpm;
    public bool SupportsSoftwareZeroRpm(bool gpu) => gpu ? SoftwareGpuZeroRpm : SoftwareCpuZeroRpm;
    public int QualifiedNonZeroFloorRpm(bool gpu) => gpu ? QualifiedNonZeroGpuFloorRpm : QualifiedNonZeroCpuFloorRpm;

    public int SelectableNativeMinRpm(bool gpu) =>
        SupportsNativeZeroRpm(gpu) ? 0 : QualifiedNonZeroFloorRpm(gpu);

    public int SelectableSoftwareMinRpm(bool gpu) =>
        SupportsSoftwareZeroRpm(gpu) ? 0 : QualifiedNonZeroFloorRpm(gpu);

    public int SelectableMinRpm(bool gpu) => SelectableSoftwareMinRpm(gpu);

    public bool IsNativeTargetRpmQualified(int stage, int rpm, bool gpu) =>
        rpm == 0
            ? SupportsNativeZeroRpm(gpu) || (stage == 0 && HasFactoryLeadInZero(gpu))
            : rpm >= QualifiedNonZeroFloorRpm(gpu) && rpm <= SelectableMaxRpm(gpu);

    public FanHardwareCapabilities ForFactoryTable(FactoryFanTable table)
    {
        if (!table.Layout.HasTerminalCustomCeiling)
            return this;
        return MaxCpuRpm == table.MaxCpuRpm && MaxGpuRpm == table.MaxGpuRpm
            ? this
            : this with { MaxCpuRpm = table.MaxCpuRpm, MaxGpuRpm = table.MaxGpuRpm };
    }

    public int SelectableMaxRpm(bool gpu) => gpu ? MaxGpuRpm : MaxCpuRpm;
}
