using System;
using System.Collections.Generic;
using System.Linq;
using PreySense.Core.Hardware;

namespace PreySense.Mode;

/// <summary>
/// Capability-gated native EC XRAM (0x0800..0x0883) fan-table compiler and synchronized writer
/// for verified Predator PHN16S-71 (ITE IT5570, ZBJ-KQ EC 1.08) hardware.
/// </summary>
public static class NativeEcFanTableController
{
    public const ushort TableBaseAddress = 0x0800;
    public const ushort FanmAddress = 0x0554;
    public const int StageCount = 12;
    public const int RecordSize = 11;
    public const int TableSizeBytes = StageCount * RecordSize; // 132 bytes
    public const int WritableStageBytes = 11 * RecordSize;     // Stages 0..10 (121 bytes); Stage 11 max slot stays immutable.

    /// <summary>
    /// Returns true only when the profile can be represented faithfully by the EC's coupled 12-stage
    /// stepped state machine (Stepped interpolation, non-slider, <= 10 stages, matching CPU/GPU breakpoints).
    /// Linear curves and independent CPU/GPU breakpoints fall back to the software headroom backend.
    /// </summary>
    public static bool CanRepresentNatively(FanCurveProfile? profile)
    {
        if (profile is null || profile.ControlMode != FanControlMode.Custom || profile.UseSlider)
            return false;

        if (profile.InterpolationMode != FanCurveInterpolationMode.Stepped)
            return false;

        var cpu = profile.CpuPoints?.OrderBy(p => p.TempC).ToList() ?? [];
        var gpu = profile.GpuPoints?.OrderBy(p => p.TempC).ToList() ?? [];
        if (cpu.Count == 0 || cpu.Count > 10)
            return false;

        if (gpu.Count > 0)
        {
            if (gpu.Count != cpu.Count)
                return false;
            for (int i = 0; i < cpu.Count; i++)
            {
                if (cpu[i].TempC != gpu[i].TempC)
                    return false;
            }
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
    /// Compiles a stepped FanCurveProfile into a 132-byte EC table while keeping the immutable
    /// factory reference untouched and preserving Stage 11's max-speed slot verbatim.
    /// </summary>
    public static bool TryCompile(FanCurveProfile profile, FactoryFanTable immutableFactory, out byte[] table132)
    {
        table132 = Array.Empty<byte>();
        if (immutableFactory is null || !CanRepresentNatively(profile))
            return false;

        table132 = EncodeFactoryTable(immutableFactory);
        var cpu = profile.CpuPoints.OrderBy(p => p.TempC).ToList();
        var gpu = (profile.GpuPoints?.Count > 0 ? profile.GpuPoints : profile.CpuPoints).OrderBy(p => p.TempC).ToList();

        int hysteresis = Math.Clamp(profile.HysteresisCelsius, 1, 15);
        byte transitionCounter = profile.DecreaseDelaySeconds <= 0
            ? (byte)0xFF
            : (byte)Math.Clamp(profile.DecreaseDelaySeconds, 1, 30);

        // Stage 0: idle baseline (0 RPM below first threshold).
        WriteStage(table132, 0, transitionCounter: 0xFF,
            cpuRise: (byte)Math.Clamp(cpu[0].TempC, 30, 105), cpuFall: 0,
            gpuRise: (byte)Math.Clamp(gpu[0].TempC, 30, 105), gpuFall: 0,
            cpuRpm: 0, gpuRpm: 0, filterFlag: 1);

        int lastCpuRpm = 0;
        int lastGpuRpm = 0;
        for (int i = 0; i < cpu.Count; i++)
        {
            int stage = i + 1;
            int cpuRpm = (int)Math.Round(immutableFactory.MaxCpuRpm * Math.Clamp(cpu[i].BoostPercent, 0, 100) / 100.0);
            int gpuRpm = (int)Math.Round(immutableFactory.MaxGpuRpm * Math.Clamp(gpu[i].BoostPercent, 0, 100) / 100.0);
            cpuRpm = Math.Clamp(cpuRpm, lastCpuRpm, immutableFactory.MaxCpuRpm);
            gpuRpm = Math.Clamp(gpuRpm, lastGpuRpm, immutableFactory.MaxGpuRpm);
            lastCpuRpm = cpuRpm;
            lastGpuRpm = gpuRpm;

            int nextRiseCpu = i + 1 < cpu.Count ? Math.Clamp(cpu[i + 1].TempC, 30, 110) : FactoryFanReference.DisabledTransitionCelsius;
            int nextRiseGpu = i + 1 < gpu.Count ? Math.Clamp(gpu[i + 1].TempC, 30, 110) : FactoryFanReference.DisabledTransitionCelsius;
            int fallCpu = Math.Clamp(cpu[i].TempC - hysteresis, 0, Math.Max(0, cpu[i].TempC - 1));
            int fallGpu = Math.Clamp(gpu[i].TempC - hysteresis, 0, Math.Max(0, gpu[i].TempC - 1));

            WriteStage(table132, stage, transitionCounter,
                (byte)nextRiseCpu, (byte)fallCpu,
                (byte)nextRiseGpu, (byte)fallGpu,
                (ushort)cpuRpm, (ushort)gpuRpm, filterFlag: 1);
        }

        // Pad remaining stages (cpu.Count + 1 .. 10) with disabled transition sentinel 127.
        for (int stage = cpu.Count + 1; stage <= 10; stage++)
        {
            WriteStage(table132, stage, 0xFF,
                FactoryFanReference.DisabledTransitionCelsius, FactoryFanReference.DisabledTransitionCelsius,
                FactoryFanReference.DisabledTransitionCelsius, FactoryFanReference.DisabledTransitionCelsius,
                (ushort)lastCpuRpm, (ushort)lastGpuRpm, filterFlag: 0);
        }

        // Stage 11 remains verbatim from immutableFactory.
        return true;
    }

    public static bool TryApplyNativeTable(
        PreySenseDriverBackend? backend,
        byte expectedFanmMode,
        ReadOnlySpan<byte> compiled132,
        out string detail)
    {
        detail = "Driver unavailable.";
        if (backend is null || !backend.IsInitialized)
            return false;
        if (compiled132.Length != TableSizeBytes)
        {
            detail = $"Invalid table length {compiled132.Length}.";
            return false;
        }

        if (!backend.TryReadIteEcXramByte(FanmAddress, out byte fanmBefore, out detail) || fanmBefore != expectedFanmMode)
        {
            detail = $"FANM mismatch before write (expected 0x{expectedFanmMode:X2}, got 0x{fanmBefore:X2}).";
            return false;
        }

        if (!backend.TryWriteIteEcXramBytes(TableBaseAddress, compiled132[..WritableStageBytes], out detail))
            return false;

        byte[] rb1 = new byte[TableSizeBytes];
        byte[] rb2 = new byte[TableSizeBytes];
        if (!backend.TryReadIteEcXramBytes(TableBaseAddress, rb1, out detail) ||
            !backend.TryReadIteEcXramBytes(TableBaseAddress, rb2, out detail))
            return false;

        if (!rb1.AsSpan(0, WritableStageBytes).SequenceEqual(compiled132[..WritableStageBytes]) ||
            !rb1.AsSpan().SequenceEqual(rb2))
        {
            detail = "Coherent EC fan-table readback verification failed.";
            return false;
        }

        if (!backend.TryReadIteEcXramByte(FanmAddress, out byte fanmAfter, out detail) || fanmAfter != expectedFanmMode)
        {
            detail = $"FANM changed during write (0x{fanmBefore:X2} -> 0x{fanmAfter:X2}); possible concurrent ROM reload.";
            return false;
        }

        detail = "Native EC fan table applied and verified.";
        return true;
    }

    public static bool TryRestoreFactoryTable(
        PreySenseDriverBackend? backend,
        FactoryFanTable immutableFactory,
        out string detail)
    {
        detail = "Driver unavailable.";
        if (backend is null || !backend.IsInitialized || immutableFactory is null)
            return false;

        byte[] factoryBytes = EncodeFactoryTable(immutableFactory);
        if (!backend.TryWriteIteEcXramBytes(TableBaseAddress, factoryBytes.AsSpan(0, WritableStageBytes), out detail))
            return false;

        byte[] rb = new byte[TableSizeBytes];
        if (!backend.TryReadIteEcXramBytes(TableBaseAddress, rb, out detail))
            return false;

        if (!rb.AsSpan(0, WritableStageBytes).SequenceEqual(factoryBytes.AsSpan(0, WritableStageBytes)))
        {
            detail = "Factory EC fan-table restoration readback mismatch.";
            return false;
        }

        detail = "Factory EC fan table restored.";
        return true;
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
