using System;
using System.Collections.Generic;
using System.Linq;
using PreySense.Core.Hardware;

namespace PreySense.Mode;

/// <summary>
/// Capability-gated native EC XRAM (0x0800..0x0883) fan-table compiler and synchronized writer
/// for verified Predator PHN16S-71 (ITE IT5570, ZBJ-KQ EC 1.08) hardware.
/// </summary>
public static partial class NativeEcFanTableController
{
    public const ushort TableBaseAddress = 0x0800;
    public const ushort FanmAddress = 0x0554;
    public const ushort FanStageAddress = 0x0555;
    public const ushort VariantSelectorAddress = MacanFanReference.VariantSelectorAddress; // 0x054E
    public const ushort LoadedSlotAddress = MacanFanReference.LoadedSlotAddress; // 0x016F
    public const ushort ExpectedChipId = 0x5570;
    public const int StageCount = 12;
    public const int RecordSize = 11;
    public const int TableSizeBytes = StageCount * RecordSize; // 132 bytes
    internal const int WritableStageCount = 11; // Stage 11 supplies the factory Custom ceiling.
    public const int EditablePointCapacity = WritableStageCount - 1;
    public const int WritableStageBytes = WritableStageCount * RecordSize;
    /// <summary>Live-validated floor (0 RPM = fan stop) for Stage 11 Custom/Max RPM boost ceiling overrides on PHN16S-71 EC 1.08.</summary>
    public const int MinSafeCustomCeilingRpm = 0;
    /// <summary>Byte offset of Stage 11 CPU/GPU RPM ceiling words (0x087F..0x0882, 4 bytes) inside the 132-byte table.</summary>
    public const int TerminalRpmCeilingOffset = (StageCount - 1) * RecordSize + 6; // 127
    public const int TerminalRpmCeilingLength = 4;
    public const ushort TerminalRpmCeilingAddress = (ushort)(TableBaseAddress + TerminalRpmCeilingOffset); // 0x087F

    /// <summary>
    /// Returns true only when the profile can be represented faithfully by the EC's coupled 12-stage
    /// stepped state machine (Stepped interpolation, non-slider, monotonic, <= 10 stages, matching CPU/GPU curves).
    /// Linear curves, non-monotonic curves, and independent CPU/GPU curves fall back to the software headroom backend.
    /// </summary>
    public static bool CanRepresentNatively(FanCurveProfile? profile, FactoryFanTable? immutableFactory = null)
    {
        if (profile is null || profile.ControlMode != FanControlMode.Custom)
            return false;

        if (immutableFactory is not null && immutableFactory.Stages.Count != StageCount)
            return false;

        if (profile.InterpolationMode != FanCurveInterpolationMode.Stepped)
            return false;

        var shared = profile.SoftwareCoolingPoints ?? [];
        var cpu = shared.Select(p => new FanControlPoint { TempC = p.CpuTempC, BoostPercent = p.CoolingPercent }).OrderBy(p => p.TempC).ToList();
        var gpu = shared.Select(p => new FanControlPoint { TempC = p.GpuTempC, BoostPercent = p.CoolingPercent }).OrderBy(p => p.TempC).ToList();
        if (cpu.Count == 0 || cpu.Count > (immutableFactory?.EditablePointCapacity ?? EditablePointCapacity))
            return false;

        // Do not silently modify non-monotonic user curves; fall back to software.
        for (int i = 1; i < cpu.Count; i++)
        {
            if (cpu[i].BoostPercent < cpu[i - 1].BoostPercent)
                return false;
        }

        if (gpu.Count > 0)
        {
            if (gpu.Count != cpu.Count)
                return false;
            for (int i = 0; i < cpu.Count; i++)
            {
                if (cpu[i].TempC != gpu[i].TempC || cpu[i].BoostPercent != gpu[i].BoostPercent)
                    return false;
            }
        }

        // If a factory reference is supplied, verify we don't exceed 10 writable stages when preserving
        // intermediate factory RPM steps inside a custom plateau.
        if (immutableFactory is not null)
        {
            var mergedTemps = CollectMergedStageTemperatures(cpu, immutableFactory);
            if (mergedTemps.Count > immutableFactory.EditablePointCapacity)
                return false;
        }

        return true;
    }

    public static byte[] EncodeFactoryTable(FactoryFanTable factory)
    {
        if (factory is null) throw new ArgumentNullException(nameof(factory));
        byte[] bytes = new byte[TableSizeBytes];
        for (int i = 0; i < StageCount && i < factory.Stages.Count; i++)
        {
            var s = factory.Stages[i];
            int p = i * RecordSize;
            bytes[p] = (byte)i;
            bytes[p + 1] = (byte)s.TransitionCounterRaw;
            bytes[p + 2] = (byte)Math.Clamp(s.CpuRiseC, 0, FactoryFanReference.DisabledTransitionCelsius);
            bytes[p + 3] = (byte)Math.Clamp(s.CpuFallC, 0, FactoryFanReference.DisabledTransitionCelsius);
            bytes[p + 4] = (byte)Math.Clamp(s.GpuRiseC, 0, FactoryFanReference.DisabledTransitionCelsius);
            bytes[p + 5] = (byte)Math.Clamp(s.GpuFallC, 0, FactoryFanReference.DisabledTransitionCelsius);
            bytes[p + 6] = (byte)(s.CpuTargetRpm >> 8);
            bytes[p + 7] = (byte)(s.CpuTargetRpm & 0xFF);
            bytes[p + 8] = (byte)(s.GpuTargetRpm >> 8);
            bytes[p + 9] = (byte)(s.GpuTargetRpm & 0xFF);
            bytes[p + 10] = (byte)s.FilterFlagRaw;
        }
        return bytes;
    }

    /// <summary>
    /// <summary>
    /// Compiles a stepped FanCurveProfile with absolute 0..Max RPM semantics
    /// (BoostPercent of verified Max). Factory stage RPM is not a floor.
    /// Preserves Stage 11 max-speed protection, factory filter flags where reused,
    /// and non-decreasing stage RPM required by FanTempCtrl.
    /// Prefer <see cref="CompileUnifiedCurve"/> + <see cref="TryEncodeNativeStages"/> for Firmware UI.
    /// </summary>
    public static bool TryCompile(FanCurveProfile profile, FactoryFanTable immutableFactory, out byte[] table132)
    {
        table132 = Array.Empty<byte>();
        if (immutableFactory is null || !CanRepresentNatively(profile, immutableFactory))
            return false;

        table132 = EncodeFactoryTable(immutableFactory);
        var cpu = (profile.SoftwareCoolingPoints ?? [])
            .Select(p => new FanControlPoint { TempC = p.CpuTempC, BoostPercent = p.CoolingPercent })
            .OrderBy(p => p.TempC)
            .ToList();
        var mergedTemps = CollectMergedStageTemperatures(cpu, immutableFactory);
        if (mergedTemps.Count == 0 || mergedTemps.Count > immutableFactory.EditablePointCapacity)
            return false;

        int hysteresis = Math.Clamp(profile.HysteresisCelsius, 0, FanCurveProfile.MaxHysteresisCelsius);
        // EC FanTempCtrl (B1:91D5) runs at 1 Hz; 0xFF = immediate transition (full 1..255 range).
        byte transitionCounter = profile.DecreaseDelaySeconds <= 0
            ? (byte)0xFF
            : (byte)Math.Clamp(profile.DecreaseDelaySeconds, 1, FanCurveProfile.MaxNativeTransitionCounter);

        var stage0 = immutableFactory.Stages[0];
        int leadCpu = 0;
        int leadGpu = 0;
        WriteStage(table132, 0, (byte)stage0.TransitionCounterRaw,
            cpuRise: (byte)Math.Clamp(mergedTemps[0], 30, 105), cpuFall: (byte)stage0.CpuFallC,
            gpuRise: (byte)Math.Clamp(mergedTemps[0], 30, 105), gpuFall: (byte)stage0.GpuFallC,
            cpuRpm: (ushort)leadCpu, gpuRpm: (ushort)leadGpu,
            filterFlag: (byte)stage0.FilterFlagRaw);

        int lastCpuRpm = leadCpu;
        int lastGpuRpm = leadGpu;
        for (int i = 0; i < mergedTemps.Count; i++)
        {
            int stage = i + 1;
            int tempC = mergedTemps[i];
            int boost = EvaluateSteppedBoost(cpu, tempC);

            int cpuRpm = immutableFactory.EstimateAbsoluteTargetRpm(boost, gpu: false);
            int gpuRpm = immutableFactory.EstimateAbsoluteTargetRpm(boost, gpu: true);
            // FanTempCtrl expects non-decreasing RPM across rising stages.
            cpuRpm = Math.Clamp(Math.Max(cpuRpm, lastCpuRpm), 0, immutableFactory.MaxCpuRpm);
            gpuRpm = Math.Clamp(Math.Max(gpuRpm, lastGpuRpm), 0, immutableFactory.MaxGpuRpm);
            lastCpuRpm = cpuRpm;
            lastGpuRpm = gpuRpm;

            int nextRise = i + 1 < mergedTemps.Count ? Math.Clamp(mergedTemps[i + 1], 30, 110) : FactoryFanReference.DisabledTransitionCelsius;
            int fall = Math.Clamp(tempC - hysteresis, 0, tempC);
            byte filterFlag = stage < immutableFactory.Stages.Count ? (byte)immutableFactory.Stages[stage].FilterFlagRaw : (byte)1;

            WriteStage(table132, stage, transitionCounter,
                (byte)nextRise, (byte)fall,
                (byte)nextRise, (byte)fall,
                (ushort)cpuRpm, (ushort)gpuRpm, filterFlag: filterFlag);
        }

        // Pad remaining stages (mergedTemps.Count + 1 .. 10) with disabled transition sentinel 127.
        for (int stage = mergedTemps.Count + 1; stage < StageCount - 1; stage++)
        {
            WriteStage(table132, stage, 0xFF,
                FactoryFanReference.DisabledTransitionCelsius, FactoryFanReference.DisabledTransitionCelsius,
                FactoryFanReference.DisabledTransitionCelsius, FactoryFanReference.DisabledTransitionCelsius,
                (ushort)lastCpuRpm, (ushort)lastGpuRpm, filterFlag: 0);
        }

        // Stage 11 remains verbatim from immutableFactory.
        return true;
    }

    public static bool TryEncodeNativeStages(
        IReadOnlyList<NativeEcStageConfig>? stages,
        FactoryFanTable? immutableFactory,
        out byte[] table132) =>
        TryEncodeNativeStages(stages, immutableFactory, out table132, out _);

    public static bool TryEncodeNativeStages(
        IReadOnlyList<NativeEcStageConfig>? stages,
        FactoryFanTable? immutableFactory,
        out byte[] table132,
        out string? failureReason,
        int? customCpuCeilingRpm = null,
        int? customGpuCeilingRpm = null)
    {
        table132 = Array.Empty<byte>();
        failureReason = null;
        if (stages is null || stages.Count == 0 || stages.Count > StageCount - 1)
        {
            failureReason = $"Firmware fan table must contain between 1 and {StageCount - 1} stages.";
            return false;
        }
        if (immutableFactory is null || immutableFactory.Stages.Count != StageCount)
        {
            failureReason = "Verified factory fan reference table is unavailable.";
            return false;
        }

        table132 = EncodeFactoryTable(immutableFactory);
        int maxCpu = immutableFactory.MaxCpuRpm;
        int maxGpu = immutableFactory.MaxGpuRpm;

        if (customCpuCeilingRpm is int cpuCeiling)
        {
            if (cpuCeiling < MinSafeCustomCeilingRpm || cpuCeiling > maxCpu)
            {
                table132 = Array.Empty<byte>();
                failureReason = $"Custom CPU ceiling ({cpuCeiling} RPM) must be within {MinSafeCustomCeilingRpm}–{maxCpu} RPM.";
                return false;
            }
            table132[TerminalRpmCeilingOffset] = (byte)(cpuCeiling >> 8);
            table132[TerminalRpmCeilingOffset + 1] = (byte)(cpuCeiling & 0xFF);
        }

        if (customGpuCeilingRpm is int gpuCeiling)
        {
            if (gpuCeiling < MinSafeCustomCeilingRpm || gpuCeiling > maxGpu)
            {
                table132 = Array.Empty<byte>();
                failureReason = $"Custom GPU ceiling ({gpuCeiling} RPM) must be within {MinSafeCustomCeilingRpm}–{maxGpu} RPM.";
                return false;
            }
            table132[TerminalRpmCeilingOffset + 2] = (byte)(gpuCeiling >> 8);
            table132[TerminalRpmCeilingOffset + 3] = (byte)(gpuCeiling & 0xFF);
        }
        int effectiveCpuCeiling = customCpuCeilingRpm ?? maxCpu;
        int effectiveGpuCeiling = customGpuCeilingRpm ?? maxGpu;
        bool trailingDisabled = false;
        int lastReachableCpuRpm = 0;
        int lastReachableGpuRpm = 0;

        for (int stage = 0; stage < StageCount - 1; stage++)
        {
            var s = stage < stages.Count ? stages[stage] : stages[^1];
            if (s.CpuRiseC is < 0 or > FactoryFanReference.DisabledTransitionCelsius ||
                s.CpuFallC is < 0 or > FactoryFanReference.DisabledTransitionCelsius ||
                s.GpuRiseC is < 0 or > FactoryFanReference.DisabledTransitionCelsius ||
                s.GpuFallC is < 0 or > FactoryFanReference.DisabledTransitionCelsius)
            {
                table132 = Array.Empty<byte>();
                failureReason = $"Stage {stage} has a temperature threshold outside 0–{FactoryFanReference.DisabledTransitionCelsius}°C.";
                return false;
            }
            if (s.CpuTargetRpm < 0 || s.CpuTargetRpm > effectiveCpuCeiling ||
                s.GpuTargetRpm < 0 || s.GpuTargetRpm > effectiveGpuCeiling)
            {
                table132 = Array.Empty<byte>();
                failureReason = $"Stage {stage} RPM target ({s.CpuTargetRpm}/{s.GpuTargetRpm}) is outside the configured 0–{effectiveCpuCeiling}/{effectiveGpuCeiling} RPM range.";
                return false;
            }
            if (s.TransitionCounter is < 1 or > 0xFF)
            {
                table132 = Array.Empty<byte>();
                failureReason = $"Stage {stage} transition delay counter ({s.TransitionCounter}) is outside 1–255.";
                return false;
            }

            int cpuRise = s.CpuRiseC;
            int gpuRise = s.GpuRiseC;
            int cpuRpm = s.CpuTargetRpm;
            int gpuRpm = s.GpuTargetRpm;

            if (trailingDisabled)
            {
                cpuRise = FactoryFanReference.DisabledTransitionCelsius;
                gpuRise = FactoryFanReference.DisabledTransitionCelsius;
                cpuRpm = Math.Clamp(Math.Max(cpuRpm, lastReachableCpuRpm), 0, maxCpu);
                gpuRpm = Math.Clamp(Math.Max(gpuRpm, lastReachableGpuRpm), 0, maxGpu);
            }
            else
            {
                lastReachableCpuRpm = Math.Max(lastReachableCpuRpm, cpuRpm);
                lastReachableGpuRpm = Math.Max(lastReachableGpuRpm, gpuRpm);
                if (cpuRise >= FactoryFanReference.DisabledTransitionCelsius &&
                    gpuRise >= FactoryFanReference.DisabledTransitionCelsius)
                {
                    trailingDisabled = true;
                }
            }

            // Preserve rising and falling thresholds independently (127°C rise does NOT imply 127°C fall).
            byte filterFlag = s.FilterEnabled ? (byte)1 : (byte)0;
            WriteStage(table132, stage, (byte)s.TransitionCounter,
                (byte)cpuRise, (byte)s.CpuFallC,
                (byte)gpuRise, (byte)s.GpuFallC,
                (ushort)cpuRpm, (ushort)gpuRpm, filterFlag);
        }

        // Verify the complete 132-byte table (including Stage 11 custom ceiling) round-trips cleanly.
        if (!FactoryFanReference.TryDecodeLiveXramTable(table132, immutableFactory.WmiMode, immutableFactory.VariantBit, out _, out string? decodeError, allowCustomTerminalCeiling: true))
        {
            table132 = Array.Empty<byte>();
            failureReason = decodeError ?? "Compiled firmware fan table failed validation.";
            return false;
        }
        return true;
    }

    /// <summary>
    /// Compiles a unified absolute-percentage cooling curve (0..100% of each fan's verified Max RPM)
    /// into 11 editable native EC stages (0..10), distributing intermediate breakpoints across unused slots
    /// and preserving internal CPU/GPU thermal offset from the factory reference.
    /// </summary>
    public static List<NativeEcStageConfig> CompileUnifiedCurve(
        IReadOnlyList<FanControlPoint> unifiedPoints,
        int leadInPercent,
        int hysteresisCelsius,
        int transitionCounter,
        FactoryFanTable immutableFactory)
    {
        ArgumentNullException.ThrowIfNull(immutableFactory);
        var pts = (unifiedPoints ?? Array.Empty<FanControlPoint>())
            .OrderBy(p => p.TempC)
            .Select(p => (TempC: Math.Clamp(p.TempC, 30, 105), Pct: Math.Clamp(p.BoostPercent, 0, 100)))
            .ToList();

        if (pts.Count == 0)
        {
            pts.Add((50, 25));
            pts.Add((65, 50));
            pts.Add((80, 75));
            pts.Add((90, 100));
        }

        // Keep explicit breakpoints and distribute remaining slots across intervals.
        int capacity = immutableFactory.EditablePointCapacity;
        var expanded = new List<(int TempC, int Pct)>(capacity);
        if (pts.Count >= capacity)
        {
            for (int i = 0; i < capacity; i++)
                expanded.Add(pts[i]);
        }
        else if (pts.Count == 1)
        {
            expanded.Add(pts[0]);
        }
        else
        {
            var temps = new SortedSet<int>(pts.Select(p => p.TempC));
            int extraSlots = capacity - temps.Count;
            if (extraSlots > 0)
            {
                int intervals = pts.Count - 1;
                for (int i = 0; i < intervals && temps.Count < capacity; i++)
                {
                    int t0 = pts[i].TempC, t1 = pts[i + 1].TempC;
                    int perInterval = Math.Max(1, extraSlots / intervals + (i < extraSlots % intervals ? 1 : 0));
                    for (int k = 1; k <= perInterval && temps.Count < capacity; k++)
                    {
                        int mid = (int)Math.Round(t0 + (t1 - t0) * (k / (double)(perInterval + 1)));
                        if (mid > t0 && mid < t1)
                            temps.Add(mid);
                    }
                }
            }
            foreach (int t in temps.Take(capacity))
            {
                int pct = InterpolatePercent(pts, t);
                if (expanded.Count > 0 && pct < expanded[^1].Pct)
                    pct = expanded[^1].Pct;
                expanded.Add((t, pct));
            }
        }

        // Compute typical CPU-GPU threshold offset from the factory table so GPU triggers appropriately earlier.
        int gpuOffsetSum = 0, gpuOffsetCount = 0;
        for (int i = 0; i < immutableFactory.Stages.Count - 1; i++)
        {
            var fs = immutableFactory.Stages[i];
            if (fs.CpuRiseC < FactoryFanReference.DisabledTransitionCelsius &&
                fs.GpuRiseC < FactoryFanReference.DisabledTransitionCelsius)
            {
                gpuOffsetSum += Math.Max(0, fs.CpuRiseC - fs.GpuRiseC);
                gpuOffsetCount++;
            }
        }
        int gpuDeltaC = gpuOffsetCount > 0 ? (int)Math.Round(gpuOffsetSum / (double)gpuOffsetCount) : 6;
        int hyst = Math.Clamp(hysteresisCelsius, 0, 10);
        int counter = Math.Clamp(transitionCounter, 1, 0xFF);
        int leadPct = Math.Clamp(leadInPercent, 0, 100);

        var result = new List<NativeEcStageConfig>(immutableFactory.Stages.Count - 1);
        int lastPct = leadPct;
        int prevCpuRise = 0;
        int prevGpuRise = 0;
        for (int stage = 0; stage < immutableFactory.Stages.Count - 1; stage++)
        {
            int pct = stage == 0
                ? leadPct
                : (stage - 1 < expanded.Count ? expanded[stage - 1].Pct : lastPct);
            pct = Math.Max(lastPct, pct);
            lastPct = pct;

            int cpuRpm = (int)Math.Round(immutableFactory.MaxCpuRpm * (pct / 100.0));
            int gpuRpm = (int)Math.Round(immutableFactory.MaxGpuRpm * (pct / 100.0));

            int cpuRise = stage < expanded.Count
                ? expanded[stage].TempC
                : FactoryFanReference.DisabledTransitionCelsius;
            int gpuRise = cpuRise >= FactoryFanReference.DisabledTransitionCelsius
                ? FactoryFanReference.DisabledTransitionCelsius
                : Math.Clamp(cpuRise - gpuDeltaC, 30, cpuRise);

            // Falling thresholds retreat relative to the temperature that entered this stage
            // (previous stage rise), matching factory EC hysteresis semantics.
            int cpuFall = stage == 0 ? 0 : Math.Max(0, prevCpuRise - hyst);
            int gpuFall = stage == 0 ? 0 : Math.Max(0, prevGpuRise - hyst);

            result.Add(new NativeEcStageConfig
            {
                CpuRiseC = cpuRise,
                CpuFallC = cpuFall,
                GpuRiseC = gpuRise,
                GpuFallC = gpuFall,
                CpuTargetRpm = cpuRpm,
                GpuTargetRpm = gpuRpm,
                TransitionCounter = counter,
                // Normal cooling stages use Acer's 5-sample filter; unused slots keep factory flags
                // (Stage 11 max-speed filter remains immutable in TryEncodeNativeStages).
                FilterEnabled = ResolveFactoryAlignedFilter(immutableFactory, stage, cpuRise)
            });

            prevCpuRise = cpuRise;
            prevGpuRise = gpuRise;
        }
        return result;
    }

    /// <summary>
    /// Aligns per-stage temperature filtering with Acer factory tables: enable for active cooling
    /// stages, preserve the original flag for unused (rise=127) slots, and never invent filtering
    /// for the immutable max-speed stage.
    /// </summary>
    public static bool ResolveFactoryAlignedFilter(FactoryFanTable factory, int stageIndex, int cpuRiseC)
    {
        if (cpuRiseC < FactoryFanReference.DisabledTransitionCelsius)
            return true;
        if (stageIndex >= 0 && stageIndex < factory.Stages.Count)
            return factory.Stages[stageIndex].FilterFlagRaw == 1;
        return false;
    }

    /// <summary>
    /// Rebuilds the simple unified absolute-% control points from the authoritative native stage table
    /// so the simple editor graph always reflects the table that will be uploaded.
    /// </summary>
    public static (List<FanControlPoint> Points, int LeadInPercent) RebuildUnifiedPointsFromStages(
        IReadOnlyList<NativeEcStageConfig> stages,
        FactoryFanTable immutableFactory)
    {
        ArgumentNullException.ThrowIfNull(stages);
        ArgumentNullException.ThrowIfNull(immutableFactory);
        int maxCpu = Math.Max(1, immutableFactory.MaxCpuRpm);
        int leadPct = stages.Count > 0
            ? Math.Clamp((int)Math.Round(stages[0].CpuTargetRpm * 100.0 / maxCpu), 0, 100)
            : 0;
        var pts = new List<FanControlPoint>();
        for (int i = 0; i < stages.Count; i++)
        {
            int rise = stages[i].CpuRiseC;
            if (rise >= FactoryFanReference.DisabledTransitionCelsius)
                break;
            int nextRpm = i + 1 < stages.Count ? stages[i + 1].CpuTargetRpm : stages[i].CpuTargetRpm;
            int pct = Math.Clamp((int)Math.Round(nextRpm * 100.0 / maxCpu), 0, 100);
            if (pts.Count > 0 && pts[^1].TempC == Math.Clamp(rise, 30, 105))
                pts[^1].BoostPercent = Math.Max(pts[^1].BoostPercent, pct);
            else
                pts.Add(new FanControlPoint { TempC = Math.Clamp(rise, 30, 105), BoostPercent = pct });
            if (pts.Count >= immutableFactory.EditablePointCapacity) break;
        }
        if (pts.Count == 0)
            pts = FanCurveProfile.CreateDefaultUnifiedNativePoints(immutableFactory);
        return (pts, leadPct);
    }

    private static int InterpolatePercent(IReadOnlyList<(int TempC, int Pct)> pts, int tempC)
    {
        if (tempC <= pts[0].TempC) return pts[0].Pct;
        if (tempC >= pts[^1].TempC) return pts[^1].Pct;
        for (int i = 1; i < pts.Count; i++)
        {
            if (tempC <= pts[i].TempC)
            {
                int t0 = pts[i - 1].TempC, t1 = pts[i].TempC;
                double f = t1 == t0 ? 0 : (tempC - t0) / (double)(t1 - t0);
                return (int)Math.Round(pts[i - 1].Pct + (pts[i].Pct - pts[i - 1].Pct) * f);
            }
        }
        return pts[^1].Pct;
    }

    public static bool IsSupportedHardware(PreySenseDriverBackend? backend, FanReferenceIdentity? identity, out string detail)
    {
        // Retained model + EC + chip gates: fan-table stage/RPM layout cannot be inferred from a
        // writable XRAM window alone. Expand via verified firmware-family profiles when evidence exists.
        if ((!FanReferenceResolver.MatchesPhn16s71(identity) && !MacanFanReference.Matches(identity)) ||
            FanHardwareCapabilities.TryGetVerified(identity)?.FirmwareTableSupported != true)
        {
            detail = "Native EC fan table requires verified Predator PHN16S-71 or PHN16-73 (EC 1.08) firmware family.";
            return false;
        }
        if (backend is null || !backend.IsInitialized)
        {
            detail = "PreySenseDriver is not initialized.";
            return false;
        }
        if (!backend.TryReadIteEcChipId(out ushort chipId, out _, out _) || chipId != ExpectedChipId)
        {
            detail = $"Expected ITE IT5570 (0x{ExpectedChipId:X4}), found 0x{chipId:X4}.";
            return false;
        }
        detail = "Verified PHN16S-71 IT5570 EC 1.08 firmware family.";
        return true;
    }

    public static bool TryApplyNativeTable(
        PreySenseDriverBackend? backend,
        FanReferenceIdentity? identity,
        byte expectedFanmMode,
        ReadOnlySpan<byte> compiled132,
        out string detail)
    {
        if (!IsSupportedHardware(backend, identity, out detail))
            return false;

        if (compiled132.Length != TableSizeBytes)
        {
            detail = $"Invalid table length {compiled132.Length}.";
            return false;
        }

        if (!TryReadAndVerifySelection(backend!, identity, expectedFanmMode,
                out byte wmiMode, out int group, out byte expectedSlot, out var factory, out detail))
        {
            return false;
        }

        byte[] factoryBytes = EncodeFactoryTable(factory!);
        if (!FactoryFanReference.TryDecodeLiveXramTable(compiled132, wmiMode, group, out var candidate, out string? decodeError, allowCustomTerminalCeiling: true))
        {
            detail = $"Invalid native EC fan table: {decodeError}";
            return false;
        }
        if (!MatchesTerminalStructure(compiled132, factoryBytes))
        {
            detail = "Requested native EC fan table Stage 11 structure does not match the active factory layout.";
            return false;
        }
        if (candidate!.MaxCpuRpm > factory!.MaxCpuRpm || candidate.MaxGpuRpm > factory.MaxGpuRpm)
        {
            detail = "Requested ceiling is above the verified cooling variant's factory limits.";
            return false;
        }

        if (!backend!.TryReadIteEcXramByte(FanStageAddress, out byte stageBefore, out detail) || stageBefore >= StageCount)
        {
            detail = $"Invalid active EC fan stage 0x{stageBefore:X2} before write.";
            return false;
        }

        // Capture current live table and require a factory-matched, positively tracked PreySense-owned,
        // or recoverable partial-mutation baseline. Unknown third-party tables are never overwritten.
        byte[] liveBytes = new byte[TableSizeBytes];
        if (!backend.TryReadIteEcXramBytes(TableBaseAddress, liveBytes, out detail) ||
            !TryClassifyLiveBaseline(liveBytes, factory, factoryBytes, wmiMode, group, expectedSlot, out byte[] beforeBytes, out detail))
        {
            detail = string.IsNullOrEmpty(detail)
                ? "Could not capture valid live EC fan table before writing."
                : detail;
            return false;
        }

        if (!MatchesTerminalStructure(liveBytes, compiled132))
        {
            detail = "Stage 11 structural bytes differ from the requested verified layout.";
            return false;
        }

        if (!CheckActiveSelection(backend, identity, expectedFanmMode, group, expectedSlot, out detail))
        {
            detail = $"Selection changed while capturing the rollback baseline ({detail}); skipped the write.";
            return false;
        }

        byte[] targetCopy = compiled132.ToArray();
        RecordWritePending((expectedSlot, group), beforeBytes, targetCopy);

        if (!TryWriteOrderedTable(backend, identity, liveBytes, compiled132, expectedFanmMode, group, expectedSlot, out detail))
        {
            bool rbOk = TryVerifiedRollback(backend, identity, beforeBytes, targetCopy, expectedFanmMode, group, expectedSlot, factoryBytes);
            detail = $"EC fan-table write failed ({detail}); rollback {(rbOk ? "verified" : "FAILED")}.";
            return false;
        }

        byte[] rb1 = new byte[TableSizeBytes];
        byte[] rb2 = new byte[TableSizeBytes];
        if (!backend.TryReadIteEcXramBytes(TableBaseAddress, rb1, out detail) ||
            !backend.TryReadIteEcXramBytes(TableBaseAddress, rb2, out detail) ||
            !rb1.AsSpan().SequenceEqual(compiled132) ||
            !rb1.AsSpan().SequenceEqual(rb2))
        {
            bool rbOk = TryVerifiedRollback(backend, identity, beforeBytes, targetCopy, expectedFanmMode, group, expectedSlot, factoryBytes);
            detail = $"Coherent 132-byte EC fan-table readback verification failed; rollback {(rbOk ? "verified" : "FAILED")}.";
            return false;
        }

        if (!CheckActiveSelection(backend, identity, expectedFanmMode, group, expectedSlot, out string selAfter))
        {
            bool rbOk = TryVerifiedRollback(backend, identity, beforeBytes, targetCopy, expectedFanmMode, group, expectedSlot, factoryBytes);
            detail = $"EC selection changed during write ({selAfter}); rollback {(rbOk ? "verified" : "FAILED")}.";
            return false;
        }

        if (targetCopy.AsSpan().SequenceEqual(factoryBytes))
            ClearTrackedOwnership((expectedSlot, group));
        else
            RecordWriteCommitted((expectedSlot, group), targetCopy);

        detail = "Native EC fan table applied and verified.";
        return true;
    }

    internal static bool MatchesTerminalStructure(ReadOnlySpan<byte> live, ReadOnlySpan<byte> reference) =>
        live.Length == TableSizeBytes && reference.Length == TableSizeBytes &&
        live[WritableStageBytes..TerminalRpmCeilingOffset].SequenceEqual(reference[WritableStageBytes..TerminalRpmCeilingOffset]) &&
        live[^1] == reference[^1];

    private static bool TryMapFanmToWmiMode(byte fanm, out byte wmiMode)
    {
        wmiMode = fanm switch
        {
            0 => 5, // Turbo
            1 => 4, // Performance
            2 => 1, // Balanced
            3 => 0, // Quiet
            4 => 6, // Eco
            _ => byte.MaxValue
        };
        return wmiMode != byte.MaxValue;
    }

    private static bool TryMapWmiModeToFanm(byte wmiMode, out byte fanm)
    {
        fanm = wmiMode switch
        {
            5 => 0,
            4 => 1,
            1 => 2,
            0 => 3,
            6 => 4,
            _ => byte.MaxValue
        };
        return fanm != byte.MaxValue;
    }

    private static bool TryDecodeCoolingGroup(FanReferenceIdentity? identity, byte selector, out int group)
    {
        if (MacanFanReference.Matches(identity))
        {
            group = MacanFanReference.DecodeCoolingGroup(selector);
            return true;
        }
        if (FanReferenceResolver.MatchesPhn16s71(identity))
        {
            group = selector & 1;
            return true;
        }
        group = 0;
        return false;
    }

    private static bool TryResolveFactoryForSelection(
        FanReferenceIdentity? identity,
        byte wmiMode,
        byte selector,
        out int group,
        out FactoryFanTable? factory,
        out string detail)
    {
        factory = null;
        if (!TryDecodeCoolingGroup(identity, selector, out group))
        {
            detail = "Unrecognized native EC fan-table layout.";
            return false;
        }

        factory = MacanFanReference.Matches(identity)
            ? MacanFanReference.GetFactoryTable(wmiMode, group)
            : FactoryFanReference.GetTable(wmiMode, group);
        if (factory is null)
        {
            detail = "Could not resolve factory reference table for active cooling group.";
            return false;
        }

        detail = string.Empty;
        return true;
    }

    private static byte ExpectedLoadedSlot(int group, byte fanm) => (byte)(group * 5 + fanm);

    private static bool TryReadAndVerifySelection(
        PreySenseDriverBackend backend,
        FanReferenceIdentity? identity,
        byte expectedFanm,
        out byte wmiMode,
        out int group,
        out byte expectedSlot,
        out FactoryFanTable? factory,
        out string detail)
    {
        group = 0;
        expectedSlot = 0;
        factory = null;
        if (!TryMapFanmToWmiMode(expectedFanm, out wmiMode))
        {
            detail = $"Unrecognized active EC fan-table mode 0x{expectedFanm:X2}.";
            return false;
        }

        if (!backend.TryReadIteEcXramByte(FanmAddress, out byte fanm, out detail))
            return false;
        if (fanm != expectedFanm)
        {
            detail = $"FANM mismatch (expected 0x{expectedFanm:X2}, got 0x{fanm:X2}).";
            return false;
        }

        if (!backend.TryReadIteEcXramByte(VariantSelectorAddress, out byte selector, out detail))
            return false;
        if (!TryResolveFactoryForSelection(identity, wmiMode, selector, out group, out factory, out detail))
            return false;

        expectedSlot = ExpectedLoadedSlot(group, expectedFanm);
        if (!backend.TryReadIteEcXramByte(LoadedSlotAddress, out byte loadedSlot, out detail))
            return false;
        if (loadedSlot != expectedSlot)
        {
            detail = $"Loaded EC fan-table slot mismatch (expected {expectedSlot} for FANM 0x{expectedFanm:X2} / group {group}, got {loadedSlot}).";
            return false;
        }

        return true;
    }

    private sealed record OwnedSlotRecord(
        byte[] CommittedBytes,
        byte[]? PendingBeforeBytes,
        IReadOnlyList<byte[]>? PendingStates);

    private static readonly object OwnershipGate = new();
    private static readonly Dictionary<(byte Slot, int Group), OwnedSlotRecord> OwnedSlotRecords = new();

    internal static bool HasOwnedTable
    {
        get { lock (OwnershipGate) return OwnedSlotRecords.Count > 0; }
    }

    internal static void ClearTrackedOwnershipForTests()
    {
        lock (OwnershipGate)
            OwnedSlotRecords.Clear();
    }

    private static bool TryGetTrackedOwnedRecord((byte Slot, int Group) key, out OwnedSlotRecord? record)
    {
        lock (OwnershipGate)
            return OwnedSlotRecords.TryGetValue(key, out record);
    }

    private static void RecordWritePending((byte Slot, int Group) key, byte[] beforeBytes, byte[] targetBytes)
    {
        lock (OwnershipGate)
        {
            byte[] committed = OwnedSlotRecords.TryGetValue(key, out var existing)
                ? existing.CommittedBytes
                : beforeBytes.ToArray();
            var states = existing?.PendingStates is { Count: > 0 } prior
                ? new List<byte[]>(prior)
                : new List<byte[]>();
            if (!states.Any(s => s.AsSpan().SequenceEqual(beforeBytes)))
                states.Add(beforeBytes.ToArray());
            if (!states.Any(s => s.AsSpan().SequenceEqual(targetBytes)))
                states.Add(targetBytes.ToArray());
            byte[] effectiveBefore = existing?.PendingBeforeBytes ?? beforeBytes.ToArray();
            OwnedSlotRecords[key] = new OwnedSlotRecord(committed, effectiveBefore, states);
        }
    }

    private static void RecordWriteCommitted((byte Slot, int Group) key, byte[] committedBytes)
    {
        lock (OwnershipGate)
            OwnedSlotRecords[key] = new OwnedSlotRecord(committedBytes.ToArray(), null, null);
    }

    private static void ClearTrackedOwnership((byte Slot, int Group) key)
    {
        lock (OwnershipGate)
            OwnedSlotRecords.Remove(key);
    }

    private static bool IsRecoverablePartialMutation(
        ReadOnlySpan<byte> live132,
        IReadOnlyList<byte[]> allowedStates,
        ReadOnlySpan<byte> factoryBytes,
        byte wmiMode,
        int group,
        FactoryFanTable factory)
    {
        if (live132.Length != TableSizeBytes || allowedStates.Count == 0)
            return false;
        if (!MatchesTerminalStructure(live132, factoryBytes))
            return false;
        if (!FactoryFanReference.TryDecodeLiveXramTable(live132, wmiMode, group, out var liveTable, out _, allowCustomTerminalCeiling: true) ||
            liveTable!.MaxCpuRpm > factory.MaxCpuRpm ||
            liveTable.MaxGpuRpm > factory.MaxGpuRpm)
            return false;

        for (int i = 0; i < TableSizeBytes; i++)
        {
            byte liveByte = live132[i];
            bool matched = false;
            for (int s = 0; s < allowedStates.Count; s++)
            {
                if (allowedStates[s].Length == TableSizeBytes && allowedStates[s][i] == liveByte)
                {
                    matched = true;
                    break;
                }
            }
            if (!matched)
                return false;
        }
        return true;
    }

    private static bool TryClassifyLiveBaseline(
        ReadOnlySpan<byte> live132,
        FactoryFanTable factory,
        ReadOnlySpan<byte> factoryBytes,
        byte wmiMode,
        int group,
        byte expectedSlot,
        out byte[] baselineBytes,
        out string detail)
    {
        if (live132.SequenceEqual(factoryBytes))
        {
            baselineBytes = factoryBytes.ToArray();
            detail = string.Empty;
            return true;
        }

        if (!MatchesTerminalStructure(live132, factoryBytes) ||
            !FactoryFanReference.TryDecodeLiveXramTable(live132, wmiMode, group, out var liveTable, out string? decodeError, allowCustomTerminalCeiling: true) ||
            liveTable!.MaxCpuRpm > factory.MaxCpuRpm ||
            liveTable.MaxGpuRpm > factory.MaxGpuRpm)
        {
            baselineBytes = [];
            detail = "Live EC fan table does not match the active cooling group's factory or PreySense-owned layout.";
            return false;
        }

        if (TryGetTrackedOwnedRecord((expectedSlot, group), out var tracked) && tracked is not null)
        {
            if (tracked.PendingStates is null && live132.SequenceEqual(tracked.CommittedBytes))
            {
                baselineBytes = tracked.CommittedBytes.ToArray();
                detail = string.Empty;
                return true;
            }

            if (tracked.PendingBeforeBytes is not null &&
                tracked.PendingStates is not null &&
                IsRecoverablePartialMutation(live132, tracked.PendingStates, factoryBytes, wmiMode, group, factory))
            {
                baselineBytes = tracked.PendingBeforeBytes.ToArray();
                detail = string.Empty;
                return true;
            }
        }

        baselineBytes = [];
        detail = "Live EC fan table is an unknown non-factory table not owned by PreySense; refusing to overwrite.";
        return false;
    }

    private static bool CheckActiveSelection(
        PreySenseDriverBackend backend,
        FanReferenceIdentity? identity,
        byte expectedFanm,
        int expectedGroup,
        byte expectedSlot,
        out string detail)
    {
        if (!CheckActiveMode(backend, expectedFanm, out detail))
            return false;
        if (!backend.TryReadIteEcXramByte(VariantSelectorAddress, out byte selector, out detail))
            return false;
        if (!TryDecodeCoolingGroup(identity, selector, out int liveGroup) || liveGroup != expectedGroup)
        {
            detail = $"Cooling group changed (expected {expectedGroup}, got {liveGroup} from 0x{selector:X2}).";
            return false;
        }
        if (!backend.TryReadIteEcXramByte(LoadedSlotAddress, out byte loadedSlot, out detail))
            return false;
        if (loadedSlot != expectedSlot)
        {
            detail = $"Loaded slot changed (expected {expectedSlot}, got {loadedSlot}).";
            return false;
        }
        return true;
    }

    private static bool TryWriteOrderedTable(
        PreySenseDriverBackend backend,
        FanReferenceIdentity? identity,
        ReadOnlySpan<byte> before,
        ReadOnlySpan<byte> desired,
        byte expectedFanm,
        int expectedGroup,
        byte expectedSlot,
        out string detail)
    {
        // Increase headroom before raising normal targets. Lower normal targets before reducing headroom.
        detail = string.Empty;
        return TryWriteRpmWord(backend, identity, before, desired, TerminalRpmCeilingOffset, expectedFanm, expectedGroup, expectedSlot, raising: true, out detail) &&
            TryWriteRpmWord(backend, identity, before, desired, TerminalRpmCeilingOffset + 2, expectedFanm, expectedGroup, expectedSlot, raising: true, out detail) &&
            (before[..WritableStageBytes].SequenceEqual(desired[..WritableStageBytes]) ||
                (CheckActiveSelection(backend, identity, expectedFanm, expectedGroup, expectedSlot, out detail) &&
                 backend.TryWriteIteEcXramBytes(TableBaseAddress, desired[..WritableStageBytes], out detail))) &&
            TryWriteRpmWord(backend, identity, before, desired, TerminalRpmCeilingOffset, expectedFanm, expectedGroup, expectedSlot, raising: false, out detail) &&
            TryWriteRpmWord(backend, identity, before, desired, TerminalRpmCeilingOffset + 2, expectedFanm, expectedGroup, expectedSlot, raising: false, out detail);
    }

    private static bool CheckActiveMode(PreySenseDriverBackend backend, byte expected, out string detail)
    {
        if (!backend.TryReadIteEcXramByte(FanmAddress, out byte current, out detail))
            return false;
        if (current == expected) return true;
        detail = $"FANM changed to 0x{current:X2}, expected 0x{expected:X2}.";
        return false;
    }

    private static bool TryWriteRpmWord(PreySenseDriverBackend backend, ReadOnlySpan<byte> before,
        ReadOnlySpan<byte> desired, int offset, byte expectedFanm, bool raising, out string detail) =>
        TryWriteRpmWordCore(backend, before, desired, offset, raising, () => CheckActiveMode(backend, expectedFanm, out _), out detail);

    private static bool TryWriteRpmWord(
        PreySenseDriverBackend backend,
        FanReferenceIdentity? identity,
        ReadOnlySpan<byte> before,
        ReadOnlySpan<byte> desired,
        int offset,
        byte expectedFanm,
        int expectedGroup,
        byte expectedSlot,
        bool raising,
        out string detail)
    {
        string selectionDetail = string.Empty;
        bool ok = TryWriteRpmWordCore(backend, before, desired, offset, raising,
            () => CheckActiveSelection(backend, identity, expectedFanm, expectedGroup, expectedSlot, out selectionDetail),
            out detail);
        if (!ok && !string.IsNullOrEmpty(selectionDetail))
            detail = selectionDetail;
        return ok;
    }

    private static bool TryWriteRpmWordCore(
        PreySenseDriverBackend backend,
        ReadOnlySpan<byte> before,
        ReadOnlySpan<byte> desired,
        int offset,
        bool raising,
        Func<bool> checkSelection,
        out string detail)
    {
        detail = string.Empty;
        int original = (before[offset] << 8) | before[offset + 1];
        int target = (desired[offset] << 8) | desired[offset + 1];
        if (original == target || (target > original) != raising) return true;

        // When the high byte changes, choose an intermediate word that cannot exceed either endpoint's maximum.
        int intermediateHighFirst = (desired[offset] << 8) | before[offset + 1];
        int first = intermediateHighFirst <= Math.Max(original, target) ? offset : offset + 1;
        int second = offset + (first == offset ? 1 : 0);
        if (before[first] != desired[first])
        {
            if (!checkSelection())
            {
                detail = "EC selection changed before writing ceiling high/low byte.";
                return false;
            }
            if (!backend.TryWriteIteEcXramBytes((ushort)(TableBaseAddress + first), desired.Slice(first, 1), out detail))
                return false;
        }
        if (before[second] != desired[second])
        {
            if (!checkSelection())
            {
                detail = "EC selection changed before writing ceiling second byte.";
                return false;
            }
            if (!backend.TryWriteIteEcXramBytes((ushort)(TableBaseAddress + second), desired.Slice(second, 1), out detail))
                return false;
        }
        return true;
    }

    private static bool TryVerifiedRollback(
        PreySenseDriverBackend backend,
        FanReferenceIdentity? identity,
        byte[] beforeBytes,
        byte[] targetBytes,
        byte expectedFanm,
        int expectedGroup,
        byte expectedSlot,
        ReadOnlySpan<byte> factoryBytes)
    {
        byte[] current = new byte[TableSizeBytes];
        if (!CheckActiveSelection(backend, identity, expectedFanm, expectedGroup, expectedSlot, out _) ||
            !backend.TryReadIteEcXramBytes(TableBaseAddress, current, out _) ||
            !MatchesTerminalStructure(current, beforeBytes))
        {
            return false;
        }

        // Only roll back a recoverable partial mutation between beforeBytes and targetBytes;
        // never overwrite an unknown third-party table that appeared mid-transaction.
        for (int i = 0; i < TableSizeBytes; i++)
        {
            if (current[i] != beforeBytes[i] && current[i] != targetBytes[i])
                return false;
        }

        bool restored = TryWriteOrderedTable(backend, identity, current, beforeBytes, expectedFanm, expectedGroup, expectedSlot, out _) &&
            VerifyRestoredBytes(backend, identity, beforeBytes, expectedFanm, expectedGroup, expectedSlot);
        if (restored)
        {
            if (beforeBytes.AsSpan().SequenceEqual(factoryBytes))
                ClearTrackedOwnership((expectedSlot, expectedGroup));
            else
                RecordWriteCommitted((expectedSlot, expectedGroup), beforeBytes);
        }
        return restored;
    }

    private static bool VerifyRestoredBytes(PreySenseDriverBackend backend, ReadOnlySpan<byte> expected, byte expectedFanm)
    {
        byte[] first = new byte[TableSizeBytes];
        byte[] second = new byte[TableSizeBytes];
        return backend.TryReadIteEcXramBytes(TableBaseAddress, first, out _) && first.AsSpan().SequenceEqual(expected) &&
            backend.TryReadIteEcXramBytes(TableBaseAddress, second, out _) && second.AsSpan().SequenceEqual(expected) &&
            backend.TryReadIteEcXramByte(FanmAddress, out byte fanm, out _) && fanm == expectedFanm;
    }

    private static bool VerifyRestoredBytes(
        PreySenseDriverBackend backend,
        FanReferenceIdentity? identity,
        ReadOnlySpan<byte> expected,
        byte expectedFanm,
        int expectedGroup,
        byte expectedSlot) =>
        VerifyRestoredBytes(backend, expected, expectedFanm) &&
        CheckActiveSelection(backend, identity, expectedFanm, expectedGroup, expectedSlot, out _);

    public static bool TryRestoreFactoryTableForActiveMode(
        PreySenseDriverBackend? backend,
        FanReferenceIdentity? identity,
        int variantBit,
        out string detail,
        bool allowWrite = true)
    {
        if (!IsSupportedHardware(backend, identity, out detail))
            return false;

        if (!backend!.TryReadIteEcXramByte(FanmAddress, out byte activeFanm, out detail))
            return false;

        if (!TryMapFanmToWmiMode(activeFanm, out byte wmiMode))
        {
            detail = "Unrecognized active EC fan-table mode.";
            return false;
        }

        if (!backend.TryReadIteEcXramByte(VariantSelectorAddress, out byte selector, out detail))
            return false;

        if (!TryResolveFactoryForSelection(identity, wmiMode, selector, out int liveGroup, out var factory, out detail))
            return false;

        if (variantBit != liveGroup)
        {
            detail = $"Cooling group selector mismatch (requested {variantBit}, live 0x{selector:X2} decoded group {liveGroup}); skipped restore.";
            return false;
        }

        byte expectedSlot = ExpectedLoadedSlot(liveGroup, activeFanm);
        if (!backend.TryReadIteEcXramByte(LoadedSlotAddress, out byte loadedSlot, out detail))
            return false;
        if (loadedSlot != expectedSlot)
        {
            detail = $"Loaded EC fan-table slot mismatch (expected {expectedSlot}, got {loadedSlot}); skipped restore.";
            return false;
        }

        return TryRestoreFactoryTable(backend, identity, factory!, out detail, allowWrite);
    }

    public static bool TryRestoreFactoryTable(
        PreySenseDriverBackend? backend,
        FanReferenceIdentity? identity,
        FactoryFanTable immutableFactory,
        out string detail,
        bool allowWrite = true)
    {
        if (!IsSupportedHardware(backend, identity, out detail))
            return false;
        if (immutableFactory is null || immutableFactory.Stages.Count != StageCount)
        {
            detail = "Immutable factory reference is null or has an invalid stage count.";
            return false;
        }

        if (!TryMapWmiModeToFanm(immutableFactory.WmiMode, out byte expFanm))
        {
            detail = "Unrecognized factory mode; skipped restore.";
            return false;
        }

        if (!TryReadAndVerifySelection(backend!, identity, expFanm,
                out _, out int liveGroup, out byte expectedSlot, out var verifiedFactory, out detail))
        {
            return false;
        }

        if (liveGroup != immutableFactory.VariantBit)
        {
            detail = $"Cooling group mismatch (factory group {immutableFactory.VariantBit}, live group {liveGroup}); never restore across groups.";
            return false;
        }

        byte[] factoryBytes = EncodeFactoryTable(immutableFactory);
        byte[] verifiedFactoryBytes = EncodeFactoryTable(verifiedFactory!);
        if (!factoryBytes.AsSpan().SequenceEqual(verifiedFactoryBytes))
        {
            detail = "Supplied factory table does not match the active cooling group's verified factory layout.";
            return false;
        }

        if (!allowWrite)
        {
            bool verified = VerifyRestoredBytes(backend!, identity, factoryBytes, expFanm, liveGroup, expectedSlot);
            detail = verified ? "Factory table verified." :
                "The active factory fan table could not be verified. An unowned table was left unchanged.";
            return verified;
        }

        byte[] live = new byte[TableSizeBytes];
        if (!backend!.TryReadIteEcXramBytes(TableBaseAddress, live, out detail) ||
            !TryClassifyLiveBaseline(live, immutableFactory, factoryBytes, immutableFactory.WmiMode, liveGroup, expectedSlot, out byte[] restoreBaseline, out detail))
        {
            detail = string.IsNullOrEmpty(detail)
                ? "Factory restore requires a factory-matched, tracked PreySense-owned, or recoverable partial-mutation table."
                : detail;
            return false;
        }

        if (live.AsSpan().SequenceEqual(factoryBytes))
        {
            ClearTrackedOwnership((expectedSlot, liveGroup));
            detail = $"Factory EC fan table restored for {immutableFactory.ModeName}.";
            return true;
        }

        RecordWritePending((expectedSlot, liveGroup), restoreBaseline, factoryBytes);

        if (!TryWriteOrderedTable(backend, identity, live, factoryBytes, expFanm, liveGroup, expectedSlot, out detail))
        {
            detail = $"Factory table write did not complete in the original selection. {detail}";
            return false;
        }

        if (!VerifyRestoredBytes(backend, identity, factoryBytes, expFanm, liveGroup, expectedSlot))
        {
            detail = "Factory EC fan-table restoration did not verify all 132 bytes and selectors in the expected mode.";
            return false;
        }

        ClearTrackedOwnership((expectedSlot, liveGroup));
        detail = $"Factory EC fan table restored for {immutableFactory.ModeName}.";
        return true;
    }

    /// <summary>
    /// Builds a Software-hybrid absolute-RPM baseline for full user control: stages 0..10 keep factory
    /// thresholds/counters/filters but target 0 RPM so Direct EC Boost <c>0..100%</c> maps across
    /// <c>0..Max</c> (including below-factory and zero-RPM). PreySense does not impose an artificial
    /// minimum cooling curve. Stage 11 max-speed protection remains immutable.
    /// </summary>
    public static byte[] BuildAbsoluteHybridBaseline(FactoryFanTable immutableFactory)
    {
        ArgumentNullException.ThrowIfNull(immutableFactory);
        byte[] table = EncodeFactoryTable(immutableFactory);
        for (int stage = 0; stage < StageCount - 1; stage++)
        {
            int off = stage * RecordSize;
            table[off + 6] = 0;
            table[off + 7] = 0;
            table[off + 8] = 0;
            table[off + 9] = 0;
        }
        return table;
    }

    private static List<int> CollectMergedStageTemperatures(IReadOnlyList<FanControlPoint> cpu, FactoryFanTable factory)
    {
        var temps = new SortedSet<int>(cpu.Select(p => p.TempC));
        int minCustomTemp = cpu[0].TempC;
        foreach (var s in factory.Stages.Skip(1).Take(factory.EditablePointCapacity))
        {
            if (s.CpuRiseC < FactoryFanReference.DisabledTransitionCelsius && s.CpuRiseC >= minCustomTemp)
                temps.Add(s.CpuRiseC);
        }
        return temps.ToList();
    }

    private static int EvaluateSteppedBoost(IReadOnlyList<FanControlPoint> points, int tempC)
    {
        int boost = 0;
        foreach (var p in points)
        {
            if (tempC >= p.TempC) boost = p.BoostPercent;
            else break;
        }
        return Math.Clamp(boost, 0, 100);
    }

    private static int EvaluateFactoryRpm(FactoryFanTable factory, int tempC, bool isCpu)
    {
        int rpm = isCpu ? factory.Stages[0].CpuTargetRpm : factory.Stages[0].GpuTargetRpm;
        for (int i = 0; i < factory.Stages.Count - 1; i++)
        {
            var s = factory.Stages[i];
            int rise = isCpu ? s.CpuRiseC : s.GpuRiseC;
            if (rise < FactoryFanReference.DisabledTransitionCelsius && tempC >= rise)
            {
                var next = factory.Stages[i + 1];
                rpm = isCpu ? next.CpuTargetRpm : next.GpuTargetRpm;
            }
        }
        return rpm;
    }

    private static void WriteStage(
        byte[] buffer,
        int stage,
        byte transitionCounter,
        byte cpuRise,
        byte cpuFall,
        byte gpuRise,
        byte gpuFall,
        ushort cpuRpm,
        ushort gpuRpm,
        byte filterFlag)
    {
        int p = stage * RecordSize;
        buffer[p] = (byte)stage;
        buffer[p + 1] = transitionCounter;
        buffer[p + 2] = cpuRise;
        buffer[p + 3] = cpuFall;
        buffer[p + 4] = gpuRise;
        buffer[p + 5] = gpuFall;
        buffer[p + 6] = (byte)(cpuRpm >> 8);
        buffer[p + 7] = (byte)(cpuRpm & 0xFF);
        buffer[p + 8] = (byte)(gpuRpm >> 8);
        buffer[p + 9] = (byte)(gpuRpm & 0xFF);
        buffer[p + 10] = filterFlag;
    }
}
