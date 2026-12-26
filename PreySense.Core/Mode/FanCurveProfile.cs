using System;

namespace PreySense.Mode;

public enum FanControlMode { Auto = 0, Max = 1, Custom = 2 }

public enum FanCurveInterpolationMode { Stepped = 0, Linear = 1 }

public enum CustomFanControlMethod { Software = 0, NativeEc = 1 }

public sealed class NativeEcStageConfig
{
    public int CpuRiseC { get; set; }
    public int CpuFallC { get; set; }
    public int GpuRiseC { get; set; }
    public int GpuFallC { get; set; }
    public int CpuTargetRpm { get; set; }
    public int GpuTargetRpm { get; set; }
    public int TransitionCounter { get; set; } = 3;
    public bool FilterEnabled { get; set; } = true;

    public NativeEcStageConfig Copy() => new()
    {
        CpuRiseC = CpuRiseC,
        CpuFallC = CpuFallC,
        GpuRiseC = GpuRiseC,
        GpuFallC = GpuFallC,
        CpuTargetRpm = CpuTargetRpm,
        GpuTargetRpm = GpuTargetRpm,
        TransitionCounter = TransitionCounter,
        FilterEnabled = FilterEnabled
    };
}

public sealed class FanControlPoint
{
    public int TempC { get; set; }
    public int BoostPercent { get; set; }
    public int? TargetRpm { get; set; }

    public FanControlPoint Copy() => new()
    {
        TempC = TempC,
        BoostPercent = BoostPercent,
        TargetRpm = TargetRpm
    };
}

public sealed class SoftwareCoolingPoint
{
    public int CpuTempC { get; set; }
    public int GpuTempC { get; set; }
    public int CoolingPercent { get; set; }
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public int? GpuCoolingPercent { get; set; }

    public int Demand(bool gpu) => gpu ? GpuCoolingPercent ?? CoolingPercent : CoolingPercent;

    public void SetDemand(bool gpu, int value)
    {
        int gpuValue = gpu ? value : Demand(true);
        if (!gpu) CoolingPercent = value;
        GpuCoolingPercent = gpuValue == CoolingPercent ? null : gpuValue;
    }

    public int? CpuTargetRpm { get; set; }
    public int? GpuTargetRpm { get; set; }

    public int? TargetRpm(bool gpu) => gpu ? GpuTargetRpm : CpuTargetRpm;
    public int Temperature(bool gpu) => gpu ? GpuTempC : CpuTempC;
    public SoftwareCoolingPoint Copy() => (SoftwareCoolingPoint)MemberwiseClone();
}

public sealed class FanCurveProfile
{
    public const int StageCount = 12;

    // --- Normal application configuration limits (Software Custom) ---
    /// <summary>Normal Software hysteresis range ceiling (0–5°C). Saved values above this remain effective until edited.</summary>
    public const int MaxSoftwareHysteresisCelsius = 5;
    /// <summary>Normal Software decrease-delay ceiling (0–5 s). Saved values above this remain effective until edited.</summary>
    public const int MaxSoftwareDecreaseDelaySeconds = 5;
    /// <summary>Software Custom interpolation is Linear only.</summary>
    public const FanCurveInterpolationMode SoftwareInterpolationMode = FanCurveInterpolationMode.Linear;

    // --- Firmware / Native EC limits ---
    /// <summary>Firmware EC user stages 1..10 (Stage 0 lead-in + immutable Stage 11). Fixed 132-byte XRAM table.</summary>
    public const int MaxFirmwareUserStages = NativeEcFanTableController.EditablePointCapacity;
    /// <summary>EC FanTempCtrl 1 Hz transition counter full range (<c>0xFF</c> = immediate).</summary>
    public const int MaxNativeTransitionCounter = 0xFF;

    // --- Shared aliases / absolute encoding ceilings (not silent UI rewrite triggers) ---
    public const int DefaultHysteresisCelsius = 3;
    /// <summary>Absolute hysteresis encoding ceiling (<c>0..126</c>). Prefer <see cref="MaxSoftwareHysteresisCelsius"/> for normal UI.</summary>
    public const int MaxHysteresisCelsius = FanStage.DisabledTripCelsius - 1;
    /// <summary>Alias of <see cref="MaxSoftwareHysteresisCelsius"/> for editor sliders.</summary>
    public const int UiMaxHysteresisCelsius = MaxSoftwareHysteresisCelsius;
    public const int DefaultDecreaseDelaySeconds = 0;
    /// <summary>Absolute decrease-delay ceiling for persisted legacy values. Prefer <see cref="MaxSoftwareDecreaseDelaySeconds"/> for normal UI.</summary>
    public const int MaxDecreaseDelaySeconds = 30;
    /// <summary>Alias of <see cref="MaxSoftwareDecreaseDelaySeconds"/> for editor sliders.</summary>
    public const int UiMaxDecreaseDelaySeconds = MaxSoftwareDecreaseDelaySeconds;
    public const int UiMaxNativeTransitionSeconds = 5;
    public static readonly int[] GenericDefaultTemperatures = [50, 60, 70, 80, 90];

    public static bool ValidTemperatures(int cpu, int gpu) => cpu is > 0 and <= 125;
    public static int CoolingTemperature(int cpu, int gpu) => gpu is > 0 and <= 125 ? Math.Max(cpu, gpu) : cpu;

    public FanControlMode ControlMode { get; set; } = FanControlMode.Auto;
    public CustomFanControlMethod CustomMethod { get; set; } = CustomFanControlMethod.Software;
    public FanCurveInterpolationMode InterpolationMode { get; set; } = FanCurveInterpolationMode.Linear;
    public int HysteresisCelsius { get; set; } = DefaultHysteresisCelsius;
    public int DecreaseDelaySeconds { get; set; } = DefaultDecreaseDelaySeconds;
    public SoftwareFanResponseMode SoftwareResponseMode { get; set; } = SoftwareFanResponseMode.Balanced;
    public CompalFanCurve? RomCurve { get; set; }
    public int? WmiCpuBoostPercent { get; set; }
    public int? WmiGpuBoostPercent { get; set; }
    public List<SoftwareCoolingPoint>? SoftwareCoolingPoints { get; set; } = CreateGenericSoftwareCoolingPoints();
    public List<FanControlPoint>? UnifiedNativePoints { get; set; }
    public int NativeLeadInPercent { get; set; } = 0;
    public int NativeHysteresisCelsius { get; set; } = DefaultHysteresisCelsius;
    public int NativeTransitionCounter { get; set; } = 0xFF;
    public bool NativeFilterEnabled { get; set; } = true;
    public List<NativeEcStageConfig>? NativeStages { get; set; }

    /// <summary>Optional live-validated Stage 11 CPU Custom/Max boost ceiling override (null = factory ceiling).</summary>
    public int? NativeCustomCpuCeilingRpm { get; set; }

    /// <summary>Optional live-validated Stage 11 GPU Custom/Max boost ceiling override (null = factory ceiling).</summary>
    public int? NativeCustomGpuCeilingRpm { get; set; }
    public FanStage[] Stages { get; set; } = DefaultRequestStages(1);

    public static List<FanControlPoint> CreateDefaultUnifiedNativePoints(FactoryFanTable? factory)
    {
        if (factory is not null && factory.MaxCpuRpm > 0)
        {
            var pts = new List<FanControlPoint>();
            for (int i = 0; i < factory.EditablePointCapacity; i++)
            {
                int rise = factory.Stages[i].CpuRiseC;
                if (rise >= FactoryFanReference.DisabledTransitionCelsius) break;
                int nextRpm = factory.Stages[i + 1].CpuTargetRpm;
                int pct = Math.Clamp((int)Math.Round(nextRpm * 100.0 / factory.MaxCpuRpm), 0, 100);
                pts.Add(new FanControlPoint { TempC = Math.Clamp(rise, 30, 105), BoostPercent = pct });
            }
            if (pts.Count > 0) return pts;
        }
        return
        [
            new FanControlPoint { TempC = 50, BoostPercent = 25 },
            new FanControlPoint { TempC = 65, BoostPercent = 50 },
            new FanControlPoint { TempC = 80, BoostPercent = 75 },
            new FanControlPoint { TempC = 90, BoostPercent = 100 }
        ];
    }

    public static List<NativeEcStageConfig> CreateDefaultNativeStages(FactoryFanTable? factory)
    {
        int editableStages = factory is null ? 0 : Math.Min(factory.Stages.Count, factory.Layout.WritableRecordCount);
        var list = new List<NativeEcStageConfig>(editableStages);
        if (factory is not null)
        {
            for (int i = 0; i < editableStages; i++)
            {
                var s = factory.Stages[i];
                list.Add(new NativeEcStageConfig
                {
                    CpuRiseC = s.CpuRiseC,
                    CpuFallC = s.CpuFallC,
                    GpuRiseC = s.GpuRiseC,
                    GpuFallC = s.GpuFallC,
                    CpuTargetRpm = s.CpuTargetRpm,
                    GpuTargetRpm = s.GpuTargetRpm,
                    TransitionCounter = s.TransitionCounterRaw,
                    FilterEnabled = s.FilterFlagRaw == 1
                });
            }
            return list;
        }
        return list;
    }

    /// <summary>
    /// Resolves the native stages against the qualified factory layout. Older Discovery
    /// builds persisted only stages 0..10; recover the missing stage 11 from this mode
    /// and cooling group's factory table without changing existing user edits.
    /// </summary>
    public List<NativeEcStageConfig> ResolveNativeStages(FactoryFanTable factory)
    {
        var stages = NativeStages ?? CreateDefaultNativeStages(factory);
        if (factory.Layout == NativeFanTableLayout.Discovery &&
            stages.Count == DiscoveryFanReference.StageCount - 1 &&
            factory.Stages.Count == DiscoveryFanReference.StageCount)
        {
            return [.. stages, CreateDefaultNativeStages(factory)[^1]];
        }
        return stages;
    }

    /// <summary>
    /// Derives coordinated Software control points from factory cooling stages,
    /// respecting hardware-specific minimum sustainable RPM, zero-RPM support, and maximum RPM.
    /// </summary>
    public static List<SoftwareCoolingPoint> CreateDefaultSoftwareCoolingPoints(
        FactoryFanTable? factoryTable,
        FanHardwareCapabilities? capabilities = null)
    {
        if (factoryTable is null) return CreateGenericSoftwareCoolingPoints();
        if (factoryTable.Layout.UsesFactoryBoost)
        {
            // Zero demand follows every factory step, including the lead-in and the last plateau.
            return factoryTable.GetEditableControlTemperatures().Union(factoryTable.GetEditableControlTemperatures(true))
                .Order().Select(t => new SoftwareCoolingPoint { CpuTempC = t, GpuTempC = t }).ToList();
        }

        var cpuThresholds = factoryTable.GetEditableControlTemperatures(gpu: false);
        var gpuThresholds = factoryTable.GetEditableControlTemperatures(gpu: true);
        if (cpuThresholds.Count == 0 || gpuThresholds.Count == 0)
            return CreateGenericSoftwareCoolingPoints();

        List<(int TempC, int Rpm)> BuildChannel(IReadOnlyList<int> thresholds, bool gpu)
        {
            int minRpm = capabilities?.SelectableSoftwareMinRpm(gpu) ?? 0;
            int maxRpm = capabilities is not null && capabilities.SelectableMaxRpm(gpu) > 0
                ? capabilities.SelectableMaxRpm(gpu)
                : Math.Max(factoryTable.MaxRpm(gpu), 1);
            int ClampRpm(int rpm) => Math.Clamp(rpm, minRpm, maxRpm);

            var samples = new SortedDictionary<int, int>();
            int anchorTemp = Math.Max(1, thresholds[0] - 1);
            samples[anchorTemp] = ClampRpm(factoryTable.FactoryTargetRpm(0, gpu));

            for (int i = 1; i < thresholds.Count; i++)
            {
                int threshold = thresholds[i];
                int rpm = i == thresholds.Count - 1
                    ? factoryTable.GetSelectableRpmRange(threshold, gpu).FactoryRpm
                    : factoryTable.GetSelectableRpmRange(threshold - 1, gpu).FactoryRpm;
                samples[threshold] = ClampRpm(rpm);
            }

            if (thresholds.Count == 1)
            {
                int threshold = thresholds[0];
                samples[threshold] = ClampRpm(factoryTable.GetSelectableRpmRange(threshold, gpu).FactoryRpm);
            }

            return samples.Select(s => (s.Key, s.Value)).ToList();
        }

        var cpu = BuildChannel(cpuThresholds, gpu: false);
        var gpu = BuildChannel(gpuThresholds, gpu: true);
        int count = Math.Min(FanStage.DisabledTripCelsius - 1, Math.Max(cpu.Count, gpu.Count));
        var result = new List<SoftwareCoolingPoint>(count);
        for (int i = 0; i < count; i++)
        {
            int upper = FanStage.DisabledTripCelsius - count + i;
            int cpuIdx = Math.Min(i, cpu.Count - 1);
            int gpuIdx = Math.Min(i, gpu.Count - 1);
            int cpuTemp = Math.Clamp(cpu[cpuIdx].TempC, i == 0 ? 1 : result[^1].CpuTempC + 1, upper);
            int gpuTemp = Math.Clamp(gpu[gpuIdx].TempC, i == 0 ? 1 : result[^1].GpuTempC + 1, upper);
            int cpuRpm = cpu[cpuIdx].Rpm;
            int gpuRpm = gpu[gpuIdx].Rpm;
            result.Add(new SoftwareCoolingPoint
            {
                CpuTempC = cpuTemp,
                GpuTempC = gpuTemp,
                CpuTargetRpm = cpuRpm,
                GpuTargetRpm = gpuRpm,
                CoolingPercent = Math.Max(
                    factoryTable.EstimateAbsoluteBoostPercent(cpuRpm, false),
                    factoryTable.EstimateAbsoluteBoostPercent(gpuRpm, true))
            });
        }
        return result;
    }

    private static List<SoftwareCoolingPoint> CreateGenericSoftwareCoolingPoints() =>
        GenericDefaultTemperatures.Select(t => new SoftwareCoolingPoint
        {
            CpuTempC = t,
            GpuTempC = t,
            CoolingPercent = 0
        }).ToList();

    /// <summary>Factory ZBJ-KQ EC 1.08 stage temperature ladders (rise/fall °C).</summary>
    public static FanStage[] DefaultStages(byte mode) => mode switch
    {
        5 => Clone(Turbo),
        4 => Clone(Performance),
        0 or 6 => Clone(QuietEco),
        _ => Clone(Balanced)
    };

    /// <summary>Legacy discrete stage array used for compatibility; new profiles use Cpu/GpuPoints.</summary>
    public static FanStage[] DefaultRequestStages(byte mode) => DefaultStages(mode);

    public static FanCurveProfile CreateDefault(
        byte mode,
        FactoryFanTable? factoryTable = null,
        FanHardwareCapabilities? capabilities = null)
    {
        return new()
        {
            ControlMode = FanControlMode.Auto,
            InterpolationMode = FanCurveInterpolationMode.Linear,
            HysteresisCelsius = DefaultHysteresisCelsius,
            DecreaseDelaySeconds = DefaultDecreaseDelaySeconds,
            SoftwareCoolingPoints = CreateDefaultSoftwareCoolingPoints(factoryTable, capabilities),
            UnifiedNativePoints = factoryTable is null ? null : CreateDefaultUnifiedNativePoints(factoryTable),
            NativeHysteresisCelsius = DefaultHysteresisCelsius,
            NativeTransitionCounter = factoryTable?.Stages[0].TransitionCounterRaw ?? 0xFF,
            NativeFilterEnabled = factoryTable is null || factoryTable.Stages[0].FilterFlagRaw == 1,
            NativeStages = factoryTable is null ? null : CreateDefaultNativeStages(factoryTable),
            Stages = DefaultRequestStages(mode)
        };
    }

    public FanCurveProfile Copy() => new()
    {
        ControlMode = ControlMode,
        CustomMethod = CustomMethod,
        InterpolationMode = InterpolationMode,
        HysteresisCelsius = HysteresisCelsius,
        DecreaseDelaySeconds = DecreaseDelaySeconds,
        SoftwareResponseMode = SoftwareResponseMode,
        RomCurve = RomCurve,
        WmiCpuBoostPercent = WmiCpuBoostPercent,
        WmiGpuBoostPercent = WmiGpuBoostPercent,
        SoftwareCoolingPoints = SoftwareCoolingPoints?.Select(point => point?.Copy()!).ToList(),
        UnifiedNativePoints = UnifiedNativePoints?.Select(p => p.Copy()).ToList(),
        NativeLeadInPercent = NativeLeadInPercent,
        NativeHysteresisCelsius = NativeHysteresisCelsius,
        NativeTransitionCounter = NativeTransitionCounter,
        NativeFilterEnabled = NativeFilterEnabled,
        NativeStages = NativeStages?.Select(s => s.Copy()).ToList(),
        NativeCustomCpuCeilingRpm = NativeCustomCpuCeilingRpm,
        NativeCustomGpuCeilingRpm = NativeCustomGpuCeilingRpm,
        Stages = Clone(Stages)
    };

    public void Normalize() => Normalize(1);

    public void Normalize(byte mode, int? nativeStageCount = null)
    {
        if (!Enum.IsDefined(ControlMode)) ControlMode = FanControlMode.Auto;
        if (!Enum.IsDefined(CustomMethod)) CustomMethod = CustomFanControlMethod.Software;
        if (!Enum.IsDefined(SoftwareResponseMode)) SoftwareResponseMode = SoftwareFanResponseMode.Balanced;
        // Software Custom is Linear-only; Firmware Native EC is intrinsically Stepped (stage table).
        InterpolationMode = SoftwareInterpolationMode;
        // Absolute encoding clamps only — normal UI ceilings are MaxSoftware* / UiMax* (do not rewrite legacy saved values here).
        HysteresisCelsius = Math.Clamp(HysteresisCelsius, 0, MaxHysteresisCelsius);
        NativeHysteresisCelsius = Math.Clamp(NativeHysteresisCelsius, 0, MaxHysteresisCelsius);
        DecreaseDelaySeconds = Math.Clamp(DecreaseDelaySeconds, 0, MaxDecreaseDelaySeconds);
        NativeTransitionCounter = Math.Clamp(NativeTransitionCounter, 1, MaxNativeTransitionCounter);
        // Firmware: Stage 0..10 editable staging (11 entries) on Macan/Predator, or 12 stages on Discovery.
        int stageLimit = nativeStageCount ?? Math.Max(MaxFirmwareUserStages + 1, DiscoveryFanReference.StageCount);
        if (NativeStages is { } native && native.Count > stageLimit)
            NativeStages = native.Take(stageLimit).ToList();
        if (NativeCustomCpuCeilingRpm is int cpuCeil)
            NativeCustomCpuCeilingRpm = Math.Clamp(cpuCeil, NativeEcFanTableController.MinSafeCustomCeilingRpm, ushort.MaxValue);
        if (NativeCustomGpuCeilingRpm is int gpuCeil)
            NativeCustomGpuCeilingRpm = Math.Clamp(gpuCeil, NativeEcFanTableController.MinSafeCustomCeilingRpm, ushort.MaxValue);
        if (UnifiedNativePoints is { Count: > MaxFirmwareUserStages })
            UnifiedNativePoints = NormalizePoints(UnifiedNativePoints, MaxFirmwareUserStages);
        Stages = NormalizeStages(Stages, mode);
        if (!HasValidSoftwareCoolingPoints(SoftwareCoolingPoints))
            SoftwareCoolingPoints = CreateGenericSoftwareCoolingPoints();
    }

    public static bool HasValidSoftwareCoolingPoints(IReadOnlyList<SoftwareCoolingPoint>? points)
    {
        if (points is not { Count: > 0 })
            return false;

        bool absolute = points[0]?.CpuTargetRpm is not null;
        int previousCpu = -1;
        int previousGpu = -1;
        foreach (var point in points)
        {
            if (point is null ||
                point.CpuTempC <= previousCpu || point.CpuTempC >= FanStage.DisabledTripCelsius ||
                point.GpuTempC <= previousGpu || point.GpuTempC >= FanStage.DisabledTripCelsius ||
                point.CoolingPercent is < 0 or > 100 || point.GpuCoolingPercent is < 0 or > 100 ||
                (absolute ? point.CpuTargetRpm is not (>= 0 and <= ushort.MaxValue) ||
                            point.GpuTargetRpm is not (>= 0 and <= ushort.MaxValue)
                          : point.CpuTargetRpm.HasValue || point.GpuTargetRpm.HasValue))
                return false;
            previousCpu = point.CpuTempC;
            previousGpu = point.GpuTempC;
        }
        return true;
    }

    public static List<FanControlPoint> ExtractPointsFromStages(FanStage[] stages, bool gpu) =>
        ExtractPointsFromStages(stages, gpu, out _);

    public static List<FanControlPoint> ExtractPointsFromStages(FanStage[] stages, bool gpu, out int leadInBoostPercent)
    {
        leadInBoostPercent = stages.Length > 0 ? Math.Clamp(stages[0].BoostPercent(gpu), 0, 100) : 0;
        var points = new List<FanControlPoint>(Math.Max(0, stages.Length - 1));
        for (int i = 0; i < stages.Length - 1; i++)
        {
            int rise = stages[i].RiseCelsius(gpu);
            if (rise >= FanStage.DisabledTripCelsius)
                break;
            points.Add(new FanControlPoint
            {
                TempC = Math.Clamp(rise, 1, FanStage.DisabledTripCelsius - 1),
                BoostPercent = Math.Clamp(stages[i + 1].BoostPercent(gpu), 0, 100)
            });
        }
        return points.Count > 0 ? CleanAndDeduplicatePoints(points) : CreateGenericPoints();
    }

    /// <summary>
    /// Normalizes Software point lists: cleans, sorts, and deduplicates while preserving
    /// every point's configured RPM/boost (including optional 0 RPM or nonzero first-point values).
    /// </summary>
    public static List<FanControlPoint> NormalizeSoftwarePoints(IEnumerable<FanControlPoint>? source)
    {
        var deduped = CleanAndDeduplicatePoints(source);
        return deduped.Count > 0 ? deduped : CreateGenericPoints();
    }

    /// <summary>
    /// Normalizes Firmware point lists and downsamples to the target table capacity.
    /// </summary>
    public static List<FanControlPoint> NormalizePoints(IEnumerable<FanControlPoint>? source, int maxCount)
    {
        if (maxCount <= 0)
            return CreateGenericPoints();

        var deduped = CleanAndDeduplicatePoints(source);

        if (deduped.Count > maxCount)
        {
            var indices = SelectDeterministicIndices(deduped.Count, maxCount);
            var reduced = new List<FanControlPoint>(maxCount);
            foreach (int idx in indices)
                reduced.Add(deduped[idx]);
            deduped = reduced;
        }

        return deduped.Count > 0 ? deduped : CreateGenericPoints();
    }

    private static List<FanControlPoint> CleanAndDeduplicatePoints(IEnumerable<FanControlPoint>? source)
    {
        var list = (source ?? Enumerable.Empty<FanControlPoint>())
            .Where(p => p is not null)
            .Select(p => new FanControlPoint
            {
                TempC = Math.Clamp(p.TempC, 0, FanStage.DisabledTripCelsius - 1),
                BoostPercent = Math.Clamp(p.BoostPercent, 0, 100),
                TargetRpm = p.TargetRpm is int rpm ? Math.Clamp(rpm, 0, ushort.MaxValue) : null
            })
            .OrderBy(p => p.TempC)
            .ToList();

        var deduped = new List<FanControlPoint>(list.Count);
        foreach (var pt in list)
        {
            if (deduped.Count > 0 && pt.TempC <= deduped[^1].TempC)
            {
                int next = deduped[^1].TempC + 1;
                if (next >= FanStage.DisabledTripCelsius) continue;
                pt.TempC = next;
            }
            deduped.Add(pt);
        }

        return deduped;
    }

    /// <summary>
    /// Deterministically selects <paramref name="maxCount"/> indices from [0, <paramref name="count"/>),
    /// always preserving the first (0) and last (<paramref name="count"/> - 1) endpoints.
    /// </summary>
    public static int[] SelectDeterministicIndices(int count, int maxCount)
    {
        if (count <= 0 || maxCount <= 0) return Array.Empty<int>();
        if (count <= maxCount) return Enumerable.Range(0, count).ToArray();
        if (maxCount == 1) return [count - 1];

        var result = new int[maxCount];
        result[0] = 0;
        result[maxCount - 1] = count - 1;
        for (int i = 1; i < maxCount - 1; i++)
        {
            int ideal = (int)Math.Round(i * (count - 1) / (double)(maxCount - 1), MidpointRounding.AwayFromZero);
            int minAllowed = result[i - 1] + 1;
            int maxAllowed = (count - 1) - (maxCount - 1 - i);
            result[i] = Math.Clamp(ideal, minAllowed, maxAllowed);
        }
        return result;
    }

    private static List<FanControlPoint> CreateGenericPoints() =>
        GenericDefaultTemperatures.Select(t => new FanControlPoint { TempC = t, BoostPercent = 0 }).ToList();

    private static FanStage[] NormalizeStages(FanStage[]? source, byte mode)
    {
        var result = DefaultRequestStages(mode);
        foreach (var stage in result)
            stage.Normalize();
        if (source is not { Length: > 0 }) return result;
        for (int i = 0; i < StageCount && i < source.Length; i++)
        {
            result[i] = source[i]?.Copy() ?? result[i];
            result[i].Normalize();
        }
        // Compact storage ends at a terminal plateau. Never restore factory trips
        // into its omitted tail: a hand-edited shorter curve must stay terminal.
        if (source.Length < StageCount)
        {
            var terminal = result[source.Length - 1];
            terminal.CpuRiseC = terminal.GpuRiseC = FanStage.DisabledTripCelsius;
            terminal.Normalize();
            for (int i = source.Length; i < StageCount; i++) result[i] = terminal.Copy();
        }
        return result;
    }

    private static FanStage[] Clone(FanStage[] source)
    {
        var copy = new FanStage[source.Length];
        for (int i = 0; i < source.Length; i++) copy[i] = source[i].Copy();
        return copy;
    }

    private static FanStage S(int cpuRise, int cpuFall, int gpuRise, int gpuFall) => new()
    {
        CpuRiseC = cpuRise, CpuFallC = cpuFall, GpuRiseC = gpuRise, GpuFallC = gpuFall,
        CpuBoostPercent = 0, GpuBoostPercent = 0
    };

    // Quiet and Eco share the same EC temperature ladder.
    private static readonly FanStage[] QuietEco =
    [
        S(57, 0, 57, 0),
        S(64, 40, 62, 40),
        S(70, 56, 66, 56),
        S(76, 65, 71, 61),
        S(81, 71, 75, 65),
        S(127, 77, 80, 70),
        S(127, 127, 127, 74),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
    ];

    private static readonly FanStage[] Balanced =
    [
        S(56, 0, 50, 0),
        S(65, 40, 56, 40),
        S(72, 55, 62, 51),
        S(78, 64, 68, 57),
        S(84, 71, 73, 63),
        S(89, 77, 77, 69),
        S(127, 83, 127, 74),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
    ];

    private static readonly FanStage[] Performance =
    [
        S(50, 0, 50, 0),
        S(54, 40, 56, 40),
        S(60, 51, 61, 51),
        S(65, 55, 66, 57),
        S(70, 61, 71, 62),
        S(75, 66, 76, 67),
        S(127, 71, 127, 72),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
    ];

    private static readonly FanStage[] Turbo =
    [
        S(55, 0, 52, 0),
        S(60, 40, 55, 40),
        S(65, 56, 58, 53),
        S(70, 61, 61, 56),
        S(74, 66, 64, 59),
        S(78, 71, 67, 62),
        S(95, 75, 86, 65),
        S(127, 85, 127, 78),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
        S(127, 127, 127, 127),
    ];
}

public static class FanCurveStorage
{
    private static PreySense.Core.Configuration.ModeFanCurveConfig GetModeFanConfig(
        PreySense.Core.Configuration.PreySenseConfig cfg, byte mode) => mode switch
    {
        0 => cfg.Fans.Quiet,
        6 => cfg.Fans.Eco,
        4 => cfg.Fans.Performance,
        5 => cfg.Fans.Turbo,
        _ => cfg.Fans.Balanced
    };

    public static FanCurveProfile Load(byte mode, FactoryFanTable? factoryTable = null, FanHardwareCapabilities? capabilities = null,
        CompalFanCurve? romCurve = null)
    {
        var profile = FanCurveProfile.CreateDefault(mode, factoryTable, capabilities);
        if (romCurve is not null)
        {
            profile.RomCurve = romCurve;
            profile.SoftwareCoolingPoints = romCurve.CreateDefaultPoints();
        }
        try
        {
            var cfg = PreySense.Core.Configuration.ConfigurationService.Instance.GetCurrent();
            var fanMode = GetModeFanConfig(cfg, mode);
            profile.ControlMode = (FanControlMode)Math.Clamp(fanMode.ControlMode, 0, 2);
            profile.CustomMethod = Enum.IsDefined((CustomFanControlMethod)cfg.Fans.CustomMethod)
                ? (CustomFanControlMethod)cfg.Fans.CustomMethod
                : CustomFanControlMethod.Software;
            // Product policy: Software interpolation is Linear only (points preserved; Stepped enum discarded).
            profile.InterpolationMode = FanCurveProfile.SoftwareInterpolationMode;
            // Absolute clamps only — values above MaxSoftwareHysteresisCelsius stay until UI edit.
            profile.HysteresisCelsius = Math.Clamp(cfg.Fans.HysteresisCelsius, 0, FanCurveProfile.MaxHysteresisCelsius);
            profile.DecreaseDelaySeconds = 0;
            profile.SoftwareResponseMode = Enum.IsDefined((SoftwareFanResponseMode)cfg.Fans.SoftwareResponseMode)
                ? (SoftwareFanResponseMode)cfg.Fans.SoftwareResponseMode
                : SoftwareFanResponseMode.Balanced;

            profile.WmiCpuBoostPercent = fanMode.WmiCpuBoostPercent;
            profile.WmiGpuBoostPercent = fanMode.WmiGpuBoostPercent;

            if (FanCurveProfile.HasValidSoftwareCoolingPoints(fanMode.SoftwareCoolingPoints))
                profile.SoftwareCoolingPoints = fanMode.SoftwareCoolingPoints!.Select(point => point.Copy()).ToList();

            if (fanMode.NativeStages?.Where(s => s is not null).Select(s => s.Copy()).ToList() is { Count: > 0 } nativeStages)
                profile.NativeStages = nativeStages;
            profile.NativeCustomCpuCeilingRpm = fanMode.NativeCustomCpuCeilingRpm;
            profile.NativeCustomGpuCeilingRpm = fanMode.NativeCustomGpuCeilingRpm;

            if (fanMode.UnifiedNativePoints is { Length: > 0 } unifiedPts)
                profile.UnifiedNativePoints = unifiedPts.Where(p => p is not null).Select(p => p.ToControlPoint()).ToList();
            profile.NativeLeadInPercent = Math.Clamp(fanMode.NativeLeadInPercent, 0, 100);
            profile.NativeHysteresisCelsius = Math.Clamp(fanMode.NativeHysteresisCelsius, 0, FanCurveProfile.MaxHysteresisCelsius);
            if (fanMode.NativeStages is { Length: > 0 } || fanMode.UnifiedNativePoints is { Length: > 0 })
            {
                profile.NativeTransitionCounter = Math.Clamp(fanMode.NativeTransitionCounter, 1, 0xFF);
                profile.NativeFilterEnabled = fanMode.NativeFilterEnabled;
            }
        }
        catch (Exception ex)
        {
            AppLogger.Log($"FanCurveProfile.Load(0x{mode:X2}) error: {ex.Message}");
        }
        if (factoryTable is { Layout: var layout } && layout == NativeFanTableLayout.Discovery)
            profile.NativeStages = profile.ResolveNativeStages(factoryTable);
        if (romCurve is not null || factoryTable?.Layout.UsesFactoryBoost == true)
            profile.CustomMethod = CustomFanControlMethod.Software;
        profile.Normalize(mode, factoryTable?.Layout == NativeFanTableLayout.Discovery ? DiscoveryFanReference.StageCount : null);
        return profile;
    }

    public static void Save(byte mode, FanCurveProfile profile, FactoryFanTable? factoryTable = null)
    {
        var saved = profile.Copy();
        if (factoryTable is { Layout: var layout } && layout == NativeFanTableLayout.Discovery)
            saved.NativeStages = saved.ResolveNativeStages(factoryTable);
        saved.Normalize(mode, factoryTable?.Layout == NativeFanTableLayout.Discovery ? DiscoveryFanReference.StageCount : null);
        PreySense.Core.Configuration.ConfigurationService.Instance.Update(cfg =>
        {
            var fanMode = GetModeFanConfig(cfg, mode);
            cfg.Fans.CustomMethod = (int)saved.CustomMethod;
            cfg.Fans.InterpolationMode = (int)saved.InterpolationMode;
            cfg.Fans.HysteresisCelsius = saved.HysteresisCelsius;
            cfg.Fans.DecreaseDelaySeconds = 0;
            cfg.Fans.SoftwareResponseMode = (int)saved.SoftwareResponseMode;
            fanMode.ControlMode = (int)saved.ControlMode;
            fanMode.WmiCpuBoostPercent = saved.WmiCpuBoostPercent;
            fanMode.WmiGpuBoostPercent = saved.WmiGpuBoostPercent;
            fanMode.SoftwareCoolingPoints = saved.SoftwareCoolingPoints?.Select(point => point.Copy()).ToArray();
            fanMode.UnifiedNativePoints = saved.UnifiedNativePoints?.Select(p => new PreySense.Core.Configuration.FanPointConfig(p)).ToArray();
            fanMode.NativeLeadInPercent = saved.NativeLeadInPercent;
            fanMode.NativeHysteresisCelsius = saved.NativeHysteresisCelsius;
            fanMode.NativeTransitionCounter = saved.NativeTransitionCounter;
            fanMode.NativeFilterEnabled = saved.NativeFilterEnabled;
            fanMode.NativeStages = saved.NativeStages?.Select(s => s.Copy()).ToArray();
            fanMode.NativeCustomCpuCeilingRpm = saved.NativeCustomCpuCeilingRpm;
            fanMode.NativeCustomGpuCeilingRpm = saved.NativeCustomGpuCeilingRpm;
        });
    }
}
