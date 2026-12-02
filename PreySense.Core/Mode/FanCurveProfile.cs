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

    public int Temperature(bool gpu) => gpu ? GpuTempC : CpuTempC;
    public SoftwareCoolingPoint Copy() => (SoftwareCoolingPoint)MemberwiseClone();
}

public sealed class FanCurveProfile
{
    public const int StageCount = 12;

    // --- Normal application configuration limits (Software Custom) ---
    /// <summary>Software Custom editable points per fan (product configuration limit).</summary>
    public const int MaxSoftwareControlPointsPerFan = 10;
    /// <summary>Normal Software hysteresis range ceiling (0–5°C). Saved values above this remain effective until edited.</summary>
    public const int MaxSoftwareHysteresisCelsius = 5;
    /// <summary>Normal Software decrease-delay ceiling (0–5 s). Saved values above this remain effective until edited.</summary>
    public const int MaxSoftwareDecreaseDelaySeconds = 5;
    /// <summary>Software Custom interpolation is Linear only.</summary>
    public const FanCurveInterpolationMode SoftwareInterpolationMode = FanCurveInterpolationMode.Linear;

    // --- Firmware / Native EC limits ---
    /// <summary>Firmware EC user stages 1..10 (Stage 0 lead-in + immutable Stage 11). Fixed 132-byte XRAM table.</summary>
    public const int MaxFirmwareUserStages = 10;
    /// <summary>EC FanTempCtrl 1 Hz transition counter full range (<c>0xFF</c> = immediate).</summary>
    public const int MaxNativeTransitionCounter = 0xFF;

    // --- Shared aliases / absolute encoding ceilings (not silent UI rewrite triggers) ---
    /// <summary>Shared editable-point alias used by Software and Firmware configuration (both 10).</summary>
    public const int MaxControlPointsPerFan = MaxSoftwareControlPointsPerFan;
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
    public int LeadInCpuBoostPercent { get; set; } = 0;
    public int LeadInGpuBoostPercent { get; set; } = 0;
    public int? WmiCpuBoostPercent { get; set; }
    public int? WmiGpuBoostPercent { get; set; }
    public List<FanControlPoint> CpuPoints { get; set; } = CreateGenericPoints();
    public List<FanControlPoint> GpuPoints { get; set; } = CreateGenericPoints();
    public List<SoftwareCoolingPoint>? SoftwareCoolingPoints { get; set; }
    public List<FanControlPoint>? UnifiedNativePoints { get; set; }
    public int NativeLeadInPercent { get; set; } = 0;
    public int NativeHysteresisCelsius { get; set; } = DefaultHysteresisCelsius;
    public int NativeTransitionCounter { get; set; } = 0xFF;
    public bool NativeFilterEnabled { get; set; } = true;
    public List<NativeEcStageConfig>? NativeStages { get; set; }
    public FanStage[] Stages { get; set; } = DefaultRequestStages(1);

    public static List<FanControlPoint> CreateDefaultUnifiedNativePoints(FactoryFanTable? factory)
    {
        if (factory is not null && factory.MaxCpuRpm > 0)
        {
            var pts = new List<FanControlPoint>();
            for (int i = 0; i < factory.Stages.Count - 1; i++)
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
        var list = new List<NativeEcStageConfig>(StageCount - 1);
        if (factory is not null)
        {
            for (int i = 0; i < StageCount - 1 && i < factory.Stages.Count; i++)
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

    public IReadOnlyList<FanControlPoint> GetPoints(bool gpu) => gpu ? GpuPoints : CpuPoints;
    public int LeadInBoostPercent(bool gpu) => gpu ? LeadInGpuBoostPercent : LeadInCpuBoostPercent;

    public void SetPoints(bool gpu, IEnumerable<FanControlPoint> points)
    {
        var normalized = NormalizeSoftwarePoints(points);
        if (gpu) GpuPoints = normalized;
        else CpuPoints = normalized;
    }

    /// <summary>Projects a legacy curve for editing without changing its stored targets or runtime behavior.</summary>
    public List<SoftwareCoolingPoint> CreateSoftwareCoolingDraft(FactoryFanTable? factory, bool absoluteOfMaxRpm)
    {
        if (SoftwareCoolingPoints is { Count: > 0 } shared)
            return shared.Select(point => point.Copy()).ToList();

        var cpu = CpuPoints.Count > 0 ? CpuPoints : CreateGenericPoints();
        var gpu = GpuPoints.Count > 0 ? GpuPoints : CreateGenericPoints();
        int count = Math.Min(MaxSoftwareControlPointsPerFan, Math.Max(cpu.Count, gpu.Count));
        var draft = new List<SoftwareCoolingPoint>(count);
        for (int i = 0; i < count; i++)
        {
            int upper = FanStage.DisabledTripCelsius - count + i;
            int cpuTemp = SampleTemperature(cpu, i, count, i == 0 ? 1 : draft[^1].CpuTempC + 1, upper);
            int gpuTemp = SampleTemperature(gpu, i, count, i == 0 ? 1 : draft[^1].GpuTempC + 1, upper);
            draft.Add(new SoftwareCoolingPoint
            {
                CpuTempC = cpuTemp,
                GpuTempC = gpuTemp,
                CoolingPercent = i == 0 ? 0 : Math.Max(
                    FanCurveFollower.EvaluateBoostAtTemperature(this, cpuTemp, false, factory, absoluteOfMaxRpm),
                    FanCurveFollower.EvaluateBoostAtTemperature(this, gpuTemp, true, factory, absoluteOfMaxRpm))
            });
        }
        return draft;
    }

    private static int SampleTemperature(IReadOnlyList<FanControlPoint> points, int index, int count, int minimum, int maximum)
    {
        double position = count == 1 ? 0 : index * (points.Count - 1.0) / (count - 1);
        int left = (int)position;
        int right = Math.Min(left + 1, points.Count - 1);
        int value = (int)Math.Round(points[left].TempC + (points[right].TempC - points[left].TempC) * (position - left));
        return Math.Clamp(value, minimum, maximum);
    }

    /// <summary>Approximates the factory steps within the Software point budget.</summary>
    public static List<FanControlPoint> CreateDefaultPoints(bool gpu, FactoryFanTable? factoryTable)
    {
        if (factoryTable is null) return CreateGenericPoints();

        var thresholds = factoryTable.GetEditableControlTemperatures(gpu);
        if (thresholds.Count == 0) return CreateGenericPoints();

        // Sample both sides of each step so the linear curve can retain plateaus as well as activation points.
        var samples = new SortedDictionary<int, int>();
        foreach (int threshold in thresholds)
        {
            samples[threshold - 1] = factoryTable.GetSelectableRpmRange(threshold - 1, gpu).FactoryRpm;
            samples[threshold] = factoryTable.GetSelectableRpmRange(threshold, gpu).FactoryRpm;
        }

        int anchor = Math.Max(1, thresholds[0] - 1);
        samples[anchor] = 0;
        var points = samples.Where(sample => sample.Key >= anchor)
            .Select(sample => new FanControlPoint { TempC = sample.Key, TargetRpm = sample.Value }).ToArray();

        // Preserve the anchor, first active target and final reachable factory target. Spend the
        // remaining points where retaining a factory sample most reduces the interpolation error.
        var retained = new SortedSet<int> { 0, points.Length - 1 };
        int activation = Array.FindIndex(points, point => point.TargetRpm > 0);
        if (activation >= 0) retained.Add(activation);
        if (thresholds.Count < MaxSoftwareControlPointsPerFan)
        {
            for (int i = 0; i < points.Length; i++)
                if (thresholds.Contains(points[i].TempC))
                    retained.Add(i);
        }
        while (retained.Count < MaxSoftwareControlPointsPerFan)
        {
            int best = -1;
            double bestError = 0;
            int left = 0;
            foreach (int right in retained)
            {
                for (int i = left + 1; i < right; i++)
                {
                    double fraction = (points[i].TempC - points[left].TempC) /
                        (double)(points[right].TempC - points[left].TempC);
                    double expected = points[left].TargetRpm!.Value +
                        fraction * (points[right].TargetRpm!.Value - points[left].TargetRpm!.Value);
                    double error = Math.Abs(points[i].TargetRpm!.Value - expected);
                    if (error > bestError)
                    {
                        best = i;
                        bestError = error;
                    }
                }
                left = right;
            }
            if (best < 0) break;
            retained.Add(best);
        }
        return retained.Select(index => points[index]).ToList();
    }

    private static List<FanControlPoint> CreateGenericPoints() =>
        GenericDefaultTemperatures.Select(t => new FanControlPoint { TempC = t, BoostPercent = 0 }).ToList();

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

    public static FanCurveProfile CreateDefault(byte mode, FactoryFanTable? factoryTable = null)
    {
        return new()
        {
            ControlMode = FanControlMode.Auto,
            InterpolationMode = FanCurveInterpolationMode.Linear,
            HysteresisCelsius = DefaultHysteresisCelsius,
            DecreaseDelaySeconds = DefaultDecreaseDelaySeconds,
            CpuPoints = CreateDefaultPoints(gpu: false, factoryTable),
            GpuPoints = CreateDefaultPoints(gpu: true, factoryTable),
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
        LeadInCpuBoostPercent = LeadInCpuBoostPercent,
        LeadInGpuBoostPercent = LeadInGpuBoostPercent,
        WmiCpuBoostPercent = WmiCpuBoostPercent,
        WmiGpuBoostPercent = WmiGpuBoostPercent,
        CpuPoints = CpuPoints.Select(p => p.Copy()).ToList(),
        GpuPoints = GpuPoints.Select(p => p.Copy()).ToList(),
        SoftwareCoolingPoints = SoftwareCoolingPoints?.Select(point => point?.Copy()!).ToList(),
        UnifiedNativePoints = UnifiedNativePoints?.Select(p => p.Copy()).ToList(),
        NativeLeadInPercent = NativeLeadInPercent,
        NativeHysteresisCelsius = NativeHysteresisCelsius,
        NativeTransitionCounter = NativeTransitionCounter,
        NativeFilterEnabled = NativeFilterEnabled,
        NativeStages = NativeStages?.Select(s => s.Copy()).ToList(),
        Stages = Clone(Stages)
    };

    public void Normalize() => Normalize(1);

    public void Normalize(byte mode)
    {
        if (!Enum.IsDefined(ControlMode)) ControlMode = FanControlMode.Auto;
        if (!Enum.IsDefined(CustomMethod)) CustomMethod = CustomFanControlMethod.Software;
        // Software Custom is Linear-only; Firmware Native EC is intrinsically Stepped (stage table).
        InterpolationMode = SoftwareInterpolationMode;
        // Absolute encoding clamps only — normal UI ceilings are MaxSoftware* / UiMax* (do not rewrite legacy saved values here).
        HysteresisCelsius = Math.Clamp(HysteresisCelsius, 0, MaxHysteresisCelsius);
        NativeHysteresisCelsius = Math.Clamp(NativeHysteresisCelsius, 0, MaxHysteresisCelsius);
        DecreaseDelaySeconds = Math.Clamp(DecreaseDelaySeconds, 0, MaxDecreaseDelaySeconds);
        NativeTransitionCounter = Math.Clamp(NativeTransitionCounter, 1, MaxNativeTransitionCounter);
        LeadInCpuBoostPercent = Math.Clamp(LeadInCpuBoostPercent, 0, 100);
        LeadInGpuBoostPercent = Math.Clamp(LeadInGpuBoostPercent, 0, 100);
        // Firmware: Stage 0..10 editable staging (11 entries); Stage 11 stays immutable outside this list.
        if (NativeStages is { Count: > MaxFirmwareUserStages + 1 })
            NativeStages = NativeStages.Take(MaxFirmwareUserStages + 1).ToList();
        if (UnifiedNativePoints is { Count: > MaxFirmwareUserStages })
            UnifiedNativePoints = NormalizePoints(UnifiedNativePoints, MaxFirmwareUserStages);
        Stages = NormalizeStages(Stages, mode);
        if (CpuPoints.Count == 0)
            CpuPoints = ExtractPointsFromStages(Stages, gpu: false, out _);
        CpuPoints = NormalizeSoftwarePoints(CpuPoints);
        LeadInCpuBoostPercent = 0;

        if (GpuPoints.Count == 0)
            GpuPoints = ExtractPointsFromStages(Stages, gpu: true, out _);
        GpuPoints = NormalizeSoftwarePoints(GpuPoints);
        LeadInGpuBoostPercent = 0;
        if (!HasValidSoftwareCoolingPoints(SoftwareCoolingPoints))
            SoftwareCoolingPoints = null;
    }

    private static bool HasValidSoftwareCoolingPoints(IReadOnlyList<SoftwareCoolingPoint>? points)
    {
        if (points is not { Count: > 0 and <= MaxSoftwareControlPointsPerFan } ||
            points[0] is not { CoolingPercent: 0 })
            return false;

        int previousCpu = 0;
        int previousGpu = 0;
        foreach (var point in points)
        {
            if (point is null ||
                point.CpuTempC <= previousCpu || point.CpuTempC >= FanStage.DisabledTripCelsius ||
                point.GpuTempC <= previousGpu || point.GpuTempC >= FanStage.DisabledTripCelsius ||
                point.CoolingPercent is < 0 or > 100)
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
        var points = new List<FanControlPoint>(MaxSoftwareControlPointsPerFan);
        for (int i = 0; i < stages.Length - 1 && points.Count < MaxSoftwareControlPointsPerFan; i++)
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
        return points.Count > 0 ? NormalizePoints(points, MaxSoftwareControlPointsPerFan) : CreateGenericPoints();
    }

    /// <summary>
    /// Normalizes Software point lists: cleans, sorts, deduplicates, ensures index 0 is a permanent
    /// 0 RPM anchor (preserving existing points as closely as possible), and downsamples to 10 points.
    /// </summary>
    public static List<FanControlPoint> NormalizeSoftwarePoints(IEnumerable<FanControlPoint>? source)
    {
        var deduped = CleanAndDeduplicatePoints(source);
        if (deduped.Count == 0)
            return CreateGenericPoints();

        EnsureSoftwareZeroRpmAnchor(deduped);

        if (deduped.Count > MaxSoftwareControlPointsPerFan)
        {
            var indices = SelectDeterministicIndices(deduped.Count, MaxSoftwareControlPointsPerFan);
            var reduced = new List<FanControlPoint>(MaxSoftwareControlPointsPerFan);
            foreach (int idx in indices)
                reduced.Add(deduped[idx]);
            deduped = reduced;
        }

        return deduped;
    }

    private static void EnsureSoftwareZeroRpmAnchor(List<FanControlPoint> points)
    {
        if (points.Count == 0) return;
        var first = points[0];
        bool isZeroAnchor = first.BoostPercent == 0 && (first.TargetRpm is null || first.TargetRpm == 0);
        if (isZeroAnchor)
            return;

        if (first.TempC > 1)
        {
            points.Insert(0, new FanControlPoint
            {
                TempC = first.TempC - 1,
                BoostPercent = 0,
                TargetRpm = first.TargetRpm.HasValue ? 0 : null
            });
        }
        else
        {
            first.BoostPercent = 0;
            if (first.TargetRpm.HasValue)
                first.TargetRpm = 0;
        }
    }

    /// <summary>
    /// Normalizes Software or Firmware point lists. Downsamples when <paramref name="maxCount"/> is exceeded
    /// (Software Custom and Firmware unified both use 10 editable points under product policy).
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
                TempC = Math.Clamp(p.TempC, 1, FanStage.DisabledTripCelsius - 1),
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

    private void SyncStagesFromPoints()
    {
        if (Stages.Length < StageCount)
            Stages = DefaultRequestStages(1);

        int cpuCount = Math.Min(CpuPoints.Count, StageCount - 1);
        for (int i = 0; i < StageCount; i++)
        {
            if (i < cpuCount)
            {
                Stages[i].CpuRiseC = CpuPoints[i].TempC;
                Stages[i + 1].CpuBoostPercent = CpuPoints[i].BoostPercent;
            }
            else if (i == cpuCount)
            {
                Stages[i].CpuRiseC = FanStage.DisabledTripCelsius;
            }
            else
            {
                Stages[i].CpuRiseC = FanStage.DisabledTripCelsius;
            }
        }

        int gpuCount = Math.Min(GpuPoints.Count, StageCount - 1);
        for (int i = 0; i < StageCount; i++)
        {
            if (i < gpuCount)
            {
                Stages[i].GpuRiseC = GpuPoints[i].TempC;
                Stages[i + 1].GpuBoostPercent = GpuPoints[i].BoostPercent;
            }
            else
            {
                Stages[i].GpuRiseC = FanStage.DisabledTripCelsius;
            }
        }

        foreach (var stage in Stages)
            stage.Normalize();
    }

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

    public static FanCurveProfile Load(byte mode, FactoryFanTable? factoryTable = null)
    {
        var profile = FanCurveProfile.CreateDefault(mode, factoryTable);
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
            // Absolute clamps only — values above MaxSoftwareHysteresisCelsius / MaxSoftwareDecreaseDelaySeconds stay until UI edit.
            profile.HysteresisCelsius = Math.Clamp(cfg.Fans.HysteresisCelsius, 0, FanCurveProfile.MaxHysteresisCelsius);
            profile.DecreaseDelaySeconds = Math.Clamp(cfg.Fans.DecreaseDelaySeconds, 0, FanCurveProfile.MaxDecreaseDelaySeconds);
            profile.LeadInCpuBoostPercent = fanMode.LeadInCpuBoostPercent;
            profile.LeadInGpuBoostPercent = fanMode.LeadInGpuBoostPercent;
            if (fanMode.Stages is { Length: > 0 } stages)
                profile.Stages = stages.Select(stage => stage?.ToFanStage() ?? new FanStage
                {
                    CpuRiseC = FanStage.DisabledTripCelsius,
                    GpuRiseC = FanStage.DisabledTripCelsius
                }).ToArray();

            if (fanMode.CpuPoints is { Length: > 0 } cpuPts)
                profile.CpuPoints = cpuPts.Where(p => p is not null).Select(p => p.ToControlPoint()).ToList();
            else if (fanMode.Stages is { Length: > 0 })
            {
                profile.CpuPoints = FanCurveProfile.ExtractPointsFromStages(profile.Stages, gpu: false, out int cpuLead);
                profile.LeadInCpuBoostPercent = Math.Max(profile.LeadInCpuBoostPercent, cpuLead);
            }

            if (fanMode.GpuPoints is { Length: > 0 } gpuPts)
                profile.GpuPoints = gpuPts.Where(p => p is not null).Select(p => p.ToControlPoint()).ToList();
            else if (fanMode.Stages is { Length: > 0 })
            {
                profile.GpuPoints = FanCurveProfile.ExtractPointsFromStages(profile.Stages, gpu: true, out int gpuLead);
                profile.LeadInGpuBoostPercent = Math.Max(profile.LeadInGpuBoostPercent, gpuLead);
            }

            profile.WmiCpuBoostPercent = fanMode.WmiCpuBoostPercent;
            profile.WmiGpuBoostPercent = fanMode.WmiGpuBoostPercent;

            if (fanMode.SoftwareCoolingPoints is { Length: > 0 } coolingPoints)
                profile.SoftwareCoolingPoints = coolingPoints.Select(point => point?.Copy()!).ToList();

            if (fanMode.NativeStages?.Where(s => s is not null).Select(s => s.Copy()).ToList() is { Count: > 0 } nativeStages)
                profile.NativeStages = nativeStages;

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
        profile.Normalize(mode);
        return profile;
    }

    public static FanControlMode DecodeControlMode(int? saved, bool legacyEnabled, bool legacyMax, int? legacyGlobalMode)
    {
        if (saved.HasValue)
            return saved.Value is >= 0 and <= 2 ? (FanControlMode)saved.Value : FanControlMode.Auto;
        if (legacyGlobalMode == 0 || !legacyEnabled) return FanControlMode.Auto;
        return legacyMax ? FanControlMode.Max : FanControlMode.Custom;
    }

    public static void Save(byte mode, FanCurveProfile profile)
    {
        var saved = profile.Copy();
        saved.Normalize(mode);
        PreySense.Core.Configuration.ConfigurationService.Instance.Update(cfg =>
        {
            var fanMode = GetModeFanConfig(cfg, mode);
            cfg.Fans.CustomMethod = (int)saved.CustomMethod;
            cfg.Fans.InterpolationMode = (int)saved.InterpolationMode;
            cfg.Fans.HysteresisCelsius = saved.HysteresisCelsius;
            cfg.Fans.DecreaseDelaySeconds = saved.DecreaseDelaySeconds;
            fanMode.ControlMode = (int)saved.ControlMode;
            fanMode.LeadInCpuBoostPercent = saved.LeadInCpuBoostPercent;
            fanMode.LeadInGpuBoostPercent = saved.LeadInGpuBoostPercent;
            fanMode.WmiCpuBoostPercent = saved.WmiCpuBoostPercent;
            fanMode.WmiGpuBoostPercent = saved.WmiGpuBoostPercent;
            fanMode.CpuPoints = saved.CpuPoints.Select(p => new PreySense.Core.Configuration.FanPointConfig(p)).ToArray();
            fanMode.GpuPoints = saved.GpuPoints.Select(p => new PreySense.Core.Configuration.FanPointConfig(p)).ToArray();
            fanMode.SoftwareCoolingPoints = saved.SoftwareCoolingPoints?.Select(point => point.Copy()).ToArray();
            fanMode.UnifiedNativePoints = saved.UnifiedNativePoints?.Select(p => new PreySense.Core.Configuration.FanPointConfig(p)).ToArray();
            fanMode.NativeLeadInPercent = saved.NativeLeadInPercent;
            fanMode.NativeHysteresisCelsius = saved.NativeHysteresisCelsius;
            fanMode.NativeTransitionCounter = saved.NativeTransitionCounter;
            fanMode.NativeFilterEnabled = saved.NativeFilterEnabled;
            fanMode.NativeStages = saved.NativeStages?.Select(s => s.Copy()).ToArray();
            fanMode.Stages = null;
        });
    }
}
