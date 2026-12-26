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

public sealed record FanReferenceIdentity(string? Model, string? BiosVersion = null, string? EcVersion = null)
{
    public string? BoardProduct { get; init; }
}

/// <summary>An approximate offline target range, never measured RPM or running EC state.</summary>
public sealed record FanRpmEstimate(int MinimumRpm, int MaximumRpm, string Description)
{
    public bool IsApproximate => true;
}

/// <summary>
/// Read-only factory reference preview for a specific WMI performance mode.
/// Unverified mode mappings return empty curves with <see cref="IsModeMappingVerified"/> = <see langword="false"/>
/// and an explicit <see cref="StatusLabel"/> instead of guessing from ROM slot order.
/// </summary>
public sealed record FactoryFanPreviewCurve(
    byte WmiMode,
    string ModeName,
    bool IsModeMappingVerified,
    string StatusLabel,
    int VariantBit,
    int CpuLeadInRpm,
    int GpuLeadInRpm,
    int[] CpuTemperatures,
    int[] CpuTargets,
    int[] GpuTemperatures,
    int[] GpuTargets,
    int? TerminalCpuRpm,
    int? TerminalGpuRpm,
    ZpcFanTable? ZpcTable = null,
    byte Fanm = 0);

/// <summary>Hardware-aware factory fan reference resolution.</summary>
public sealed class FanReferenceResolution
{
    private readonly Func<byte, FactoryFanPreviewCurve?>? _previewProvider;
    private readonly FanHardwareProfile? _profile;

    internal FanReferenceResolution(
        bool hasVerifiedReference,
        string referenceSource,
        int variantBit,
        FanVariantSource variantSource,
        FanReferenceIdentity? identity = null,
        string? variantDetail = null,
        bool hasReadOnlyPreview = false,
        bool supportsDirectEcVariantSelector = false,
        NativeFanTableLayout? layout = null,
        Func<byte, FactoryFanPreviewCurve?>? previewProvider = null,
        bool requiresAcForNativeFanEdits = false,
        FanHardwareProfile? profile = null)
    {
        HasVerifiedReference = hasVerifiedReference;
        ReferenceSource = referenceSource;
        VariantBit = variantBit;
        VariantSource = variantSource;
        Identity = identity;
        VariantDetail = variantDetail;
        HasReadOnlyPreview = hasReadOnlyPreview;
        SupportsDirectEcVariantSelector = supportsDirectEcVariantSelector;
        Layout = layout;
        RequiresAcForNativeFanEdits = requiresAcForNativeFanEdits;
        _previewProvider = previewProvider;
        _profile = profile;
    }

    public bool HasVerifiedReference { get; }
    public bool HasReadOnlyPreview { get; }
    /// <summary>
    /// True when the resolved identity has a verified read-only EC XRAM variant selector (e.g. XRAM[0x054E].0
    /// on PHN16S-71 EC 1.08 or PH16-73 ZPC EC 1.05), independent of production write eligibility.
    /// </summary>
    public bool SupportsDirectEcVariantSelector { get; }
    public bool RequiresAcForNativeFanEdits { get; }
    public NativeFanTableLayout? Layout { get; }
    public bool OemMaxUsesLiveTerminalCeiling =>
        Layout == NativeFanTableLayout.Neo16S || Layout == NativeFanTableLayout.Macan;
    public string ReferenceSource { get; }
    public int VariantBit { get; }
    public FanVariantSource VariantSource { get; }
    public bool IsVariantAssumed =>
        (HasVerifiedReference || HasReadOnlyPreview) && VariantSource == FanVariantSource.AssumedDefaultVariant0;
    public FanReferenceIdentity? Identity { get; }
    public string? VariantDetail { get; }
    public bool IsCompass => Layout == NativeFanTableLayout.Compass;
    public bool IsMacan => Layout == NativeFanTableLayout.Macan;
    public bool IsDiscovery => Layout == NativeFanTableLayout.Discovery;

    public int? FirmwareMaxCpuRpm => !HasVerifiedReference
        ? null
        : ResolveProfile()?.GetFactoryTable?.Invoke(1, VariantBit)?.MaxCpuRpm
          ?? ResolveProfile()?.Capabilities.MaxCpuRpm
          ?? FactoryFanReference.GetTable(1, VariantBit).MaxCpuRpm;
    public int? FirmwareMaxGpuRpm => !HasVerifiedReference
        ? null
        : ResolveProfile()?.GetFactoryTable?.Invoke(1, VariantBit)?.MaxGpuRpm
          ?? ResolveProfile()?.Capabilities.MaxGpuRpm
          ?? FactoryFanReference.GetTable(1, VariantBit).MaxGpuRpm;

    public FactoryFanTable? TryGetTable(byte mode) =>
        !HasVerifiedReference ? null : ResolveProfile()?.GetFactoryTable is { } provider
            ? provider(mode, VariantBit) : GetTable(mode, VariantBit);

    public FactoryFanTable GetTable(byte mode, int? variantBit = null)
    {
        int effectiveVariant = variantBit ?? VariantBit;
        var profile = ResolveProfile();
        if (profile?.GetFactoryTable is { } provider)
            return provider(mode, effectiveVariant) ?? throw new ArgumentOutOfRangeException(nameof(mode));
        return FactoryFanReference.GetTable(mode, effectiveVariant);
    }

    private FanHardwareProfile? ResolveProfile() =>
        _profile ?? (Layout == NativeFanTableLayout.Compass ? FanHardwareProfileRegistry.Compass
            : Layout == NativeFanTableLayout.Macan ? FanHardwareProfileRegistry.Macan
            : Layout == NativeFanTableLayout.Discovery ? FanHardwareProfileRegistry.Discovery
            : Layout == NativeFanTableLayout.Neo16S ? FanHardwareProfileRegistry.Neo16S
            : null);

    /// <summary>
    /// Resolves a read-only factory preview for <paramref name="wmiMode"/> on preview-capable models
    /// (e.g., PH16-73 ZPC EC 1.05). Returns <see langword="null"/> when no read-only preview provider applies.
    /// </summary>
    public FactoryFanPreviewCurve? TryGetReadOnlyPreview(byte wmiMode) =>
        HasReadOnlyPreview ? _previewProvider?.Invoke(wmiMode) : null;

    public FactoryFanTable? TryGetZpcFactoryTable(byte wmiMode) =>
        TryGetReadOnlyPreview(wmiMode) is { IsModeMappingVerified: true, ZpcTable: not null } preview
            ? preview.ZpcTable.ToFactoryFanTable(preview.ModeName, wmiMode, preview.VariantBit, preview.Fanm)
            : null;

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
            variantSource: FanVariantSource.AssumedDefaultVariant0,
            supportsDirectEcVariantSelector: true,
            layout: NativeFanTableLayout.Neo16S);

    public static FanReferenceResolution Unsupported(
        FanReferenceIdentity? identity = null,
        string? reason = null,
        NativeFanTableLayout? layout = null) =>
        new(
            hasVerifiedReference: false,
            referenceSource: reason ?? "Unavailable (percentage boost only)",
            variantBit: 0,
            variantSource: FanVariantSource.None,
            identity: identity,
            layout: layout);

    internal static bool MatchesPhn16s71(FanReferenceIdentity? identity) =>
        identity is not null &&
        (string.Equals(identity.Model?.Trim(), "PHN16S-71", StringComparison.OrdinalIgnoreCase) ||
         string.Equals(identity.Model?.Trim(), FactoryFanReference.Model, StringComparison.OrdinalIgnoreCase)) &&
        IsPhn16s71VerifiedEc(identity.EcVersion);

    public static FanReferenceResolution Resolve(
        FanReferenceIdentity? identity,
        int? measuredCpuMaxRpm = null,
        int? measuredGpuMaxRpm = null,
        int? directEcVariantBit = null,
        string? directEcDetail = null,
        FactoryFanTable? observedFactoryTable = null)
    {
        if (identity is null || string.IsNullOrWhiteSpace(identity.Model))
            return Unsupported(identity);

        var profile = FanHardwareProfileRegistry.TryResolve(identity);
        if (profile is not null)
        {
            return profile.ResolveReference(
                identity,
                measuredCpuMaxRpm,
                measuredGpuMaxRpm,
                directEcVariantBit,
                directEcDetail,
                observedFactoryTable);
        }

        if (FanHardwareProfileRegistry.TryResolveGated(identity) is { } gatedResolution)
            return gatedResolution;

        if (identity.Model.Contains("PHN16S-71", StringComparison.OrdinalIgnoreCase) &&
            !IsPhn16s71VerifiedEc(identity.EcVersion))
        {
            string ecLabel = string.IsNullOrWhiteSpace(identity.EcVersion) ? "unknown" : identity.EcVersion.Trim();
            return Unsupported(identity, $"Unverified EC version '{ecLabel}' (percentage boost only)");
        }

        return Unsupported(identity);
    }

    internal static FanReferenceResolution ResolveNeo16S(
        FanReferenceIdentity identity,
        int? measuredCpuMaxRpm,
        int? measuredGpuMaxRpm,
        int? directEcVariantBit,
        string? directEcDetail,
        FactoryFanTable? observedFactoryTable)
    {
        if (directEcVariantBit is 0 or 1)
        {
            return new(
                hasVerifiedReference: true,
                referenceSource: $"{FactoryFanReference.Model} (ZBJ-KQ EC {FactoryFanReference.EcVersion})",
                variantBit: directEcVariantBit.Value,
                variantSource: FanVariantSource.DirectEcXramSelector,
                identity: identity,
                variantDetail: directEcDetail,
                supportsDirectEcVariantSelector: true,
                layout: NativeFanTableLayout.Neo16S,
                profile: FanHardwareProfileRegistry.Neo16S);
        }

        var (variantBit, variantSource) = InferPhn16s71Variant(measuredCpuMaxRpm, measuredGpuMaxRpm);
        return new(
            hasVerifiedReference: true,
            referenceSource: $"{FactoryFanReference.Model} (ZBJ-KQ EC {FactoryFanReference.EcVersion})",
            variantBit: variantBit,
            variantSource: variantSource,
            identity: identity,
            supportsDirectEcVariantSelector: true,
            layout: NativeFanTableLayout.Neo16S,
            profile: FanHardwareProfileRegistry.Neo16S);
    }

    internal static FanReferenceResolution ResolveMacan(
        FanReferenceIdentity identity,
        int? measuredCpuMaxRpm,
        int? measuredGpuMaxRpm,
        int? directEcVariantBit,
        string? directEcDetail,
        FactoryFanTable? observedFactoryTable)
    {
        bool hasGroup = directEcVariantBit is >= 0 and < 4;
        int group = directEcVariantBit.GetValueOrDefault();
        return new(
            hasVerifiedReference: true,
            referenceSource: "Predator PHN16-73 (Macan_ARX EC 1.08)",
            variantBit: hasGroup ? group : 0,
            variantSource: hasGroup ? FanVariantSource.DirectEcXramSelector : FanVariantSource.AssumedDefaultVariant0,
            identity: identity,
            variantDetail: directEcDetail,
            hasReadOnlyPreview: hasGroup,
            supportsDirectEcVariantSelector: true,
            layout: NativeFanTableLayout.Macan,
            previewProvider: hasGroup ? mode => MacanFanReference.GetPreview(mode, group) : null,
            profile: FanHardwareProfileRegistry.Macan);
    }

    internal static FanReferenceResolution ResolveDiscovery(
        FanReferenceIdentity identity,
        int? measuredCpuMaxRpm,
        int? measuredGpuMaxRpm,
        int? directEcVariantBit,
        string? directEcDetail,
        FactoryFanTable? observedFactoryTable)
    {
        bool groupKnown = directEcVariantBit is >= 0 and < 4;
        return new FanReferenceResolution(
            hasVerifiedReference: groupKnown,
            referenceSource: groupKnown ? $"{identity.Model} ({identity.BoardProduct} ZGRB-E EC 1.06)"
                : "ZGRB-E native reference; live factory qualification pending",
            variantBit: directEcVariantBit.GetValueOrDefault(),
            variantSource: groupKnown ? FanVariantSource.DirectEcXramSelector : FanVariantSource.None,
            identity: identity, variantDetail: directEcDetail,
            supportsDirectEcVariantSelector: true, layout: NativeFanTableLayout.Discovery,
            profile: FanHardwareProfileRegistry.Discovery);
    }

    internal static FanReferenceResolution ResolveCompass(FanReferenceIdentity identity) =>
        new(
            hasVerifiedReference: true,
            referenceSource: "Predator PHN16-71 (ZGRJ EC 1.05)",
            variantBit: 0,
            variantSource: FanVariantSource.None,
            identity: identity,
            hasReadOnlyPreview: true,
            supportsDirectEcVariantSelector: false,
            layout: NativeFanTableLayout.Compass,
            previewProvider: BuildCompassPreviewCurve,
            profile: FanHardwareProfileRegistry.Compass);

    private static FactoryFanPreviewCurve BuildCompassPreviewCurve(byte wmiMode)
    {
        var cpu = CompassFanReference.GetRisingCurveForMode(wmiMode, gpu: false);
        var gpu = CompassFanReference.GetRisingCurveForMode(wmiMode, gpu: true);
        int terminalCpu = cpu.Targets.Prepend(cpu.LeadIn).Max();
        int terminalGpu = gpu.Targets.Prepend(gpu.LeadIn).Max();
        return new FactoryFanPreviewCurve(
            WmiMode: wmiMode,
            ModeName: FormatWmiModeName(wmiMode),
            IsModeMappingVerified: true,
            StatusLabel: string.Empty,
            VariantBit: 0,
            CpuLeadInRpm: cpu.LeadIn,
            GpuLeadInRpm: gpu.LeadIn,
            CpuTemperatures: cpu.Temperatures,
            CpuTargets: cpu.Targets,
            GpuTemperatures: gpu.Temperatures,
            GpuTargets: gpu.Targets,
            TerminalCpuRpm: terminalCpu,
            TerminalGpuRpm: terminalGpu,
            ZpcTable: null);
    }

    internal static FanReferenceResolution ResolveZpcLayoutPreview(
        FanReferenceIdentity identity,
        int? directEcVariantBit,
        string? directEcDetail,
        FactoryFanTable? observedFactoryTable)
    {
        bool zpd = ZpdFanReference.Matches(identity);
        string reference = zpd ? "Predator PH18-73 ZPD EC 1.09" : "Predator PH16-73 ZPC EC 1.05";
        int cpuCeiling = zpd ? ZpdFanReference.MaximumRpm : ZpcFanReference.VerifiedTerminalCpuRpm;
        int gpuCeiling = zpd ? ZpdFanReference.MaximumRpm : ZpcFanReference.VerifiedTerminalGpuRpm;
        if (observedFactoryTable?.Layout != NativeFanTableLayout.Emira)
            observedFactoryTable = null;
        directEcVariantBit = observedFactoryTable?.VariantBit ?? directEcVariantBit;
        bool hasDirectVariant = directEcVariantBit is 0 or 1;
        int variantBit = hasDirectVariant ? directEcVariantBit!.Value : 0;
        var variantSource = hasDirectVariant
            ? FanVariantSource.DirectEcXramSelector
            : FanVariantSource.AssumedDefaultVariant0;
        string variantDetail = hasDirectVariant
            ? (directEcDetail ?? $"EC XRAM[0x{ZpcFanReference.VariantSelectorAddress:X4}].0 = {variantBit}")
            : $"Assumed variant 0 (both cooling variants share {cpuCeiling}/{gpuCeiling} RPM terminal ceilings; XRAM[0x{ZpcFanReference.VariantSelectorAddress:X4}].0 selects the variant).";

        return new FanReferenceResolution(
            hasVerifiedReference: false,
            referenceSource: $"{reference} (mode-specific factory reference)",
            variantBit: variantBit,
            variantSource: variantSource,
            identity: identity,
            variantDetail: variantDetail,
            hasReadOnlyPreview: true,
            supportsDirectEcVariantSelector: true,
            layout: NativeFanTableLayout.Emira,
            previewProvider: mode => BuildZpcLayoutPreviewCurve(
                mode, variantBit, observedFactoryTable, zpd, reference, cpuCeiling, gpuCeiling),
            requiresAcForNativeFanEdits: zpd);
    }

    private static FactoryFanPreviewCurve BuildZpcLayoutPreviewCurve(
        byte wmiMode, int variantBit, FactoryFanTable? observedFactoryTable, bool zpd,
        string reference, int cpuCeiling, int gpuCeiling)
    {
        string modeName = FormatWmiModeName(wmiMode);
        ZpcFanTable? zpcTable = null;
        byte fanm = 0;
        if (!zpd)
            ZpcFanReference.TryGetVerifiedFactoryTable(wmiMode, variantBit, out zpcTable, out fanm);
        if (observedFactoryTable?.WmiMode == wmiMode)
        {
            fanm = (byte)observedFactoryTable.EcModeCode;
            zpcTable = new ZpcFanTable(observedFactoryTable.Stages);
        }
        if (zpcTable is not null)
        {
            var cpu = zpcTable.GetRisingCurve(gpu: false);
            var gpu = zpcTable.GetRisingCurve(gpu: true);
            return new FactoryFanPreviewCurve(
                WmiMode: wmiMode,
                ModeName: modeName,
                IsModeMappingVerified: true,
                StatusLabel: $"Verified {modeName} factory preview ({reference}, FANM {fanm}, variant {variantBit}).",
                VariantBit: variantBit,
                CpuLeadInRpm: cpu.LeadIn,
                GpuLeadInRpm: gpu.LeadIn,
                CpuTemperatures: cpu.Temperatures,
                CpuTargets: cpu.Targets,
                GpuTemperatures: gpu.Temperatures,
                GpuTargets: gpu.Targets,
                TerminalCpuRpm: zpcTable.CpuCustomCeilingRpm,
                TerminalGpuRpm: zpcTable.GpuCustomCeilingRpm,
                ZpcTable: zpcTable,
                Fanm: fanm);
        }

        return new FactoryFanPreviewCurve(
            WmiMode: wmiMode,
            ModeName: modeName,
            IsModeMappingVerified: false,
            StatusLabel: $"Unverified mode mapping on {reference}: a verified factory reference is unavailable for {modeName} (0x{wmiMode:X2}).",
            VariantBit: variantBit,
            CpuLeadInRpm: 0,
            GpuLeadInRpm: 0,
            CpuTemperatures: Array.Empty<int>(),
            CpuTargets: Array.Empty<int>(),
            GpuTemperatures: Array.Empty<int>(),
            GpuTargets: Array.Empty<int>(),
            TerminalCpuRpm: cpuCeiling,
            TerminalGpuRpm: gpuCeiling,
            ZpcTable: null);
    }

    internal static string FormatWmiModeName(byte wmiMode) =>
        WmiFanModeMapping.FormatName(wmiMode);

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
