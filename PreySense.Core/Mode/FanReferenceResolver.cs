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
    DefaultVariant0 = 1,
    InferredFromMeasuredMaxRpm = 2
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
        FanReferenceIdentity? identity = null)
    {
        HasVerifiedReference = hasVerifiedReference;
        ReferenceSource = referenceSource;
        VariantBit = variantBit;
        VariantSource = variantSource;
        Identity = identity;
    }

    public bool HasVerifiedReference { get; }
    public string ReferenceSource { get; }
    public int VariantBit { get; }
    public FanVariantSource VariantSource { get; }
    public FanReferenceIdentity? Identity { get; }

    public int? FirmwareMaxCpuRpm => HasVerifiedReference ? FactoryFanReference.GetTable(1, VariantBit).MaxCpuRpm : null;
    public int? FirmwareMaxGpuRpm => HasVerifiedReference ? FactoryFanReference.GetTable(1, VariantBit).MaxGpuRpm : null;

    public FactoryFanTable? TryGetTable(byte mode) =>
        HasVerifiedReference ? FactoryFanReference.GetTable(mode, VariantBit) : null;

    public FactoryFanTable GetTable(byte mode, int? variantBit = null) =>
        FactoryFanReference.GetTable(mode, variantBit ?? VariantBit);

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

/// <summary>Resolves model- and firmware-specific factory fan references without fabricating RPMs for unknown laptops.</summary>
public static class FanReferenceResolver
{
    public static FanReferenceResolution BundledFallback { get; } =
        new(
            hasVerifiedReference: true,
            referenceSource: $"{FactoryFanReference.Model} (ZBJ-KQ EC {FactoryFanReference.EcVersion})",
            variantBit: 0,
            variantSource: FanVariantSource.DefaultVariant0);

    public static FanReferenceResolution Unsupported(FanReferenceIdentity? identity = null) =>
        new(
            hasVerifiedReference: false,
            referenceSource: "Unavailable (percentage boost only)",
            variantBit: 0,
            variantSource: FanVariantSource.None,
            identity: identity);

    public static FanReferenceResolution Resolve(
        FanReferenceIdentity? identity,
        int? measuredCpuMaxRpm = null,
        int? measuredGpuMaxRpm = null)
    {
        if (!IsPhn16s71Compatible(identity))
            return Unsupported(identity);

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
        int validCount = 0;
        long dist0 = 0;
        long dist1 = 0;

        if (measuredCpuMaxRpm is > 0 and var cpu)
        {
            validCount++;
            dist0 += Math.Abs(cpu - 6800);
            dist1 += Math.Abs(cpu - 4850);
        }

        if (measuredGpuMaxRpm is > 0 and var gpu)
        {
            validCount++;
            dist0 += Math.Abs(gpu - 6400);
            dist1 += Math.Abs(gpu - 4900);
        }

        if (validCount == 0)
            return (0, FanVariantSource.DefaultVariant0);

        return (dist1 < dist0 ? 1 : 0, FanVariantSource.InferredFromMeasuredMaxRpm);
    }

    private static bool IsPhn16s71Compatible(FanReferenceIdentity? identity)
    {
        if (identity is null || string.IsNullOrWhiteSpace(identity.Model))
            return false;
        if (!identity.Model.Contains("PHN16S-71", StringComparison.OrdinalIgnoreCase))
            return false;
        if (string.IsNullOrWhiteSpace(identity.EcVersion))
            return true;
        string ec = identity.EcVersion.Trim();
        return ec.Equals("1.08", StringComparison.OrdinalIgnoreCase)
            || ec.Equals("1.8", StringComparison.OrdinalIgnoreCase);
    }
}
