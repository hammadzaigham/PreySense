namespace PreySense.Mode;

public enum FanControlBackend
{
    PercentageBoost = 0,
    FactoryReferenceHeadroom = 1,
    NativeFanTable = 2
}

public enum FanVariantSource
{
    None = 0,
    AssumedDefaultVariant0 = 1,
    InferredFromMeasuredMaxRpm = 2,
    DirectEcXramSelector = 3
}

public sealed record FanReferenceIdentity(string? Model, string? BiosVersion = null, string? EcVersion = null);

/// <summary>An approximate offline target range, never measured RPM or running EC state.</summary>
public sealed record FanRpmEstimate(int MinimumRpm, int MaximumRpm, string Description)
{
    public bool IsApproximate => true;
}

/// <summary>Hardware-aware factory fan reference resolution.</summary>
public sealed class FanReferenceResolution
{
    internal FanReferenceResolution(
        bool hasVerifiedReference,
        string referenceSource,
        int variantBit,
        FanVariantSource variantSource,
        FanReferenceIdentity? identity = null,
        string? variantDetail = null,
        bool isCompass = false)
    {
        HasVerifiedReference = hasVerifiedReference;
        ReferenceSource = referenceSource;
        VariantBit = variantBit;
        VariantSource = variantSource;
        Identity = identity;
        VariantDetail = variantDetail;
        IsCompass = isCompass;
    }

    public bool HasVerifiedReference { get; }
    public string ReferenceSource { get; }
    public int VariantBit { get; }
    public FanVariantSource VariantSource { get; }
    public bool IsVariantAssumed => HasVerifiedReference && !IsCompass && VariantSource == FanVariantSource.AssumedDefaultVariant0;
    public FanReferenceIdentity? Identity { get; }
    public string? VariantDetail { get; }
    public bool IsCompass { get; }

    public int? FirmwareMaxCpuRpm => !HasVerifiedReference
        ? null
        : IsCompass
            ? FanHardwareCapabilities.Phn1671Ec105.MaxCpuRpm
            : FactoryFanReference.GetTable(1, VariantBit).MaxCpuRpm;
    public int? FirmwareMaxGpuRpm => !HasVerifiedReference
        ? null
        : IsCompass
            ? FanHardwareCapabilities.Phn1671Ec105.MaxGpuRpm
            : FactoryFanReference.GetTable(1, VariantBit).MaxGpuRpm;

    public FactoryFanTable? TryGetTable(byte mode) =>
        !HasVerifiedReference ? null : GetTable(mode, VariantBit);

    public FactoryFanTable GetTable(byte mode, int? variantBit = null) =>
        IsCompass
            ? FactoryFanReference.CreateCompassTable(mode)
            : FactoryFanReference.GetTable(mode, variantBit ?? VariantBit);

    /// <summary>Unknown state: range across every reachable normal factory stage.</summary>
    public FanRpmEstimate EstimateRange(byte mode, int percent, bool gpu = false, int? variantBit = null)
    {
        var table = GetTable(mode, variantBit);
        return Range(table, 0, table.LastNormalStageIndex(), percent, gpu,
            "Approximate offline range across factory stages; running EC state is unknown.");
    }

    /// <summary>
    /// Steady rising-temperature reference for the selected sensor. The other sensor is unknown,
    /// so the upper bound includes hotter coupled stages. This excludes transient delay/fault
    /// overrides and does not reconstruct the running EC's hysteresis or stage.
    /// </summary>
    public FanRpmEstimate EstimateAtTemperature(byte mode, int temperatureC, int percent,
        bool gpu = false, int? variantBit = null)
    {
        if (temperatureC is < 0 or > 125) throw new ArgumentOutOfRangeException(nameof(temperatureC));
        var table = GetTable(mode, variantBit);
        int last = table.LastNormalStageIndex();
        int risingStage = table.FindRisingStage(temperatureC, gpu);
        return Range(table, risingStage, last, percent, gpu,
            "Approximate steady rising-temperature reference; other sensor and EC hysteresis are unknown. Transition delays and overrides are excluded.");
    }

    private static FanRpmEstimate Range(FactoryFanTable table, int first, int last,
        int percent, bool gpu, string description)
    {
        int minimum = int.MaxValue, maximum = int.MinValue;
        for (int stage = first; stage <= last; stage++)
        {
            int rpm = table.EstimateCustomTargetRpm(stage, percent, gpu);
            minimum = Math.Min(minimum, rpm);
            maximum = Math.Max(maximum, rpm);
        }
        return new(minimum, maximum, description);
    }
}

/// <summary>
/// Resolves model- and firmware-specific factory fan references without fabricating RPMs for
/// unknown laptops or unverified EC versions. Absolute factory tables remain PHN16S-71 EC 1.08
/// gated until community reports prove an equivalent fan-table firmware family; readable EC
/// addresses alone are never treated as proof of compatible stage/RPM semantics.
/// </summary>
public static class FanReferenceResolver
{
    public const int VariantInferenceToleranceRpm = 600;

    public static FanReferenceResolution BundledFallback { get; } =
        new(
            hasVerifiedReference: true,
            referenceSource: $"{FactoryFanReference.Model} (ZBJ-KQ EC {FactoryFanReference.EcVersion})",
            variantBit: 0,
            variantSource: FanVariantSource.AssumedDefaultVariant0);

    public static FanReferenceResolution Unsupported(FanReferenceIdentity? identity = null, string? reason = null) =>
        new(
            hasVerifiedReference: false,
            referenceSource: reason ?? "Unavailable (percentage boost only)",
            variantBit: 0,
            variantSource: FanVariantSource.None,
            identity: identity);

    public static FanReferenceResolution Resolve(
        FanReferenceIdentity? identity,
        int? measuredCpuMaxRpm = null,
        int? measuredGpuMaxRpm = null,
        int? directEcVariantBit = null,
        string? directEcDetail = null)
    {
        if (CompassFanReference.Matches(identity))
        {
            return new(
                hasVerifiedReference: true,
                referenceSource: $"Predator PHN16-71 (ZGRJ EC {identity!.EcVersion!.Trim()})",
                variantBit: 0,
                variantSource: FanVariantSource.None,
                identity: identity,
                isCompass: true);
        }

        if (identity is null || string.IsNullOrWhiteSpace(identity.Model) ||
            !identity.Model.Contains("PHN16S-71", StringComparison.OrdinalIgnoreCase))
        {
            return Unsupported(identity);
        }

        if (!IsPhn16s71VerifiedEc(identity.EcVersion))
        {
            string ecLabel = string.IsNullOrWhiteSpace(identity.EcVersion) ? "unknown" : identity.EcVersion.Trim();
            return Unsupported(identity, $"Unverified EC version '{ecLabel}' (percentage boost only)");
        }

        if (directEcVariantBit is 0 or 1)
        {
            return new(
                hasVerifiedReference: true,
                referenceSource: $"{FactoryFanReference.Model} (ZBJ-KQ EC {FactoryFanReference.EcVersion})",
                variantBit: directEcVariantBit.Value,
                variantSource: FanVariantSource.DirectEcXramSelector,
                identity: identity,
                variantDetail: directEcDetail);
        }

        var (variantBit, variantSource) = InferPhn16s71Variant(measuredCpuMaxRpm, measuredGpuMaxRpm);
        return new(
            hasVerifiedReference: true,
            referenceSource: $"{FactoryFanReference.Model} (ZBJ-KQ EC {FactoryFanReference.EcVersion})",
            variantBit: variantBit,
            variantSource: variantSource,
            identity: identity);
    }

    public static (int VariantBit, FanVariantSource Source) InferPhn16s71Variant(
        int? measuredCpuMaxRpm,
        int? measuredGpuMaxRpm)
    {
        int? cpuMatch = MatchSingleFanVariant(measuredCpuMaxRpm, v0Target: 6800, v1Target: 4850);
        int? gpuMatch = MatchSingleFanVariant(measuredGpuMaxRpm, v0Target: 6400, v1Target: 4900);

        bool hasCpu = measuredCpuMaxRpm is > 0;
        bool hasGpu = measuredGpuMaxRpm is > 0;

        if (!hasCpu && !hasGpu)
            return (0, FanVariantSource.AssumedDefaultVariant0);

        // Reject if a provided measurement falls outside tolerance or if CPU and GPU disagree.
        if (hasCpu && cpuMatch is null)
            return (0, FanVariantSource.AssumedDefaultVariant0);
        if (hasGpu && gpuMatch is null)
            return (0, FanVariantSource.AssumedDefaultVariant0);
        if (cpuMatch.HasValue && gpuMatch.HasValue && cpuMatch.Value != gpuMatch.Value)
            return (0, FanVariantSource.AssumedDefaultVariant0);

        int resolved = cpuMatch ?? gpuMatch ?? 0;
        return (resolved, FanVariantSource.InferredFromMeasuredMaxRpm);
    }

    private static int? MatchSingleFanVariant(int? measuredRpm, int v0Target, int v1Target)
    {
        if (measuredRpm is not > 0 and var _)
            return null;
        int rpm = measuredRpm.Value;
        bool nearV0 = Math.Abs(rpm - v0Target) <= VariantInferenceToleranceRpm;
        bool nearV1 = Math.Abs(rpm - v1Target) <= VariantInferenceToleranceRpm;
        if (nearV0 && !nearV1) return 0;
        if (nearV1 && !nearV0) return 1;
        return null;
    }

    private static bool IsPhn16s71VerifiedEc(string? ecVersion)
    {
        if (string.IsNullOrWhiteSpace(ecVersion))
            return false;
        string ec = ecVersion.Trim();
        return ec.Equals("1.08", StringComparison.OrdinalIgnoreCase)
            || ec.Equals("1.8", StringComparison.OrdinalIgnoreCase);
    }
}
