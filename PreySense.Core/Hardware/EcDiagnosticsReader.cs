using System;
using System.Collections.Generic;
using PreySense.Helpers;

namespace PreySense.Core.Hardware;

public sealed record EcBacklightRegisters(
    bool EnabledFlag,
    bool ActiveFlag,
    int BrightnessStep,
    int PwmBrightnessPercent,
    int ConfiguredTimeoutSeconds,
    int RemainingCountdownSeconds,
    bool WakeReloadFlag);

public sealed record EcDiagnosticsSnapshot(
    bool? VgafDgpuActive = null,
    bool? UmasFlag = null,
    byte? RawActpCode = null,
    int? AdapterWattageWatts = null,
    int? FirmwareCalculatedAdapterWatts = null,
    int? ChargerInputCurrentRegister = null,
    double? EcRequestedPl1Watts = null,
    double? EcRequestedPl2Watts = null,
    /// <summary>EC staging at XRAM 0x08C2 (0.125 W LSB). PECI-packed with Tau 0x21; host MSR 0x65C enforcement unproven.</summary>
    int? PlatformPeciLimit08C2Raw = null,
    /// <summary>EC staging at XRAM 0x08C4 (0.125 W LSB). PECI-packed with Tau 0x01.</summary>
    int? PlatformPeciLimit08C4Raw = null,
    /// <summary>EC staging at XRAM 0x08C6 (0.125 W LSB). Extended bytes at 0x08C8/0x08C9.</summary>
    int? PlatformPeciLimit08C6Raw = null,
    /// <summary>EC staging at ERAM 0x05A4 (0.125 W LSB). ACTP/hybrid writer; PECI packing differs from 0x08C2.</summary>
    int? HybridPeciLimit05A4Raw = null,
    bool? HybridPowerThrottled = null,
    int? ActiveFanStage = null,
    int? CpuTemperatureC = null,
    int? GpuTemperatureC = null,
    int? CpuFanRpm = null,
    int? GpuFanRpm = null,
    double? BatteryTemperatureC = null,
    int? BatteryVoltageMv = null,
    int? BatteryCurrentMa = null,
    IReadOnlyList<int>? BatteryCellVoltagesMv = null,
    string? EcChipId = null,
    string? AccessMechanism = null,
    EcBacklightRegisters? BacklightRegisters = null);

/// <summary>
/// Coherent Direct EC thermal/fan snapshot from verified Predator ERAM.
/// Prefer this over repeated Acer <c>GetGamingSysInfo</c> WMI polls.
/// </summary>
public readonly record struct EcThermalTelemetry(
    int? CpuTempC,
    int? GpuTempC,
    int? CpuRpm,
    int? GpuRpm,
    int? FanStage,
    bool DgpuActive);

/// <summary>
/// Read-only diagnostics and demand-driven telemetry reader for verified Acer/ITE EC XRAM/ERAM fields.
/// Gated by platform ERAM signature (PHN16S-71 0xFE800500) and ITE Super I/O EC2I chip verification.
/// </summary>
public static class EcDiagnosticsReader
{
    public const ulong Phn16s71EramBase = 0xFE800500UL;
    private const ushort XramAdapterWattage = 0x012E;
    private const ushort XramHybridThrottle = 0x013C;
    private const ushort XramChargerInputCurrent = 0x05DE;
    private const ushort XramPlatformPeci08C2 = 0x08C2;
    private const ushort XramPlatformPeci08C4 = 0x08C4;
    private const ushort XramPlatformPeci08C6 = 0x08C6;
    private const byte EramHybridPeciLimitOffset = 0xA4;
    private const byte HybridThrottleBit = 0x20;
    private const byte VgafBit = 0x10;
    private const byte EramPl1Offset = 0x14;
    private const byte EramPl2Offset = 0x16;
    private const byte EramCell1Offset = 0x22;
    private const byte EramBacklightFlagsOffset = 0x48;
    private const byte EramFlagsOffset = 0x4E;
    private const byte EramFanStageOffset = 0x55;
    private const byte EramCpuTempOffset = 0x58;
    private const byte EramGpuTempOffset = 0x59;
    private const byte EramCpuFanRpmOffset = 0x5C;
    private const byte EramWakeFlagsOffset = 0x61;
    private const byte EramGpuFanRpmOffset = 0x6A;
    private const byte EramActpOffset = 0x6D;
    private const byte EramBatteryTempOffset = 0x7A;
    private const byte EramBatteryCurrentOffset = 0x7E;
    private const byte EramBatteryVoltageOffset = 0x82;
    private const byte EramBacklightTimeoutOffset = 0xF2;
    private const ushort XramBacklightStep = 0x032F;
    private const ushort XramBacklightCountdown = 0x0A0A;
    private const ushort XramBacklightPwm = 0x0F44;

    public static int? DecodeAdapterWattageFromActp(byte actp) =>
        AdapterPowerLimitService.DecodePhn16s71ActpWatts(actp);

    /// <summary>
    /// Predator Quanta ERAM telemetry is enabled when a live ERAM base is discovered and a
    /// Predator ERM4 signature verifies the neighboring firmware image. Model name is a hint
    /// for catalog fallback only — a readable address alone is never enough.
    /// </summary>
    public static bool IsPhn16s71EramSupported(IPhysicalMemoryByteAccess? memory, string? model)
    {
        if (memory is null)
            return false;

        if (TryResolveVerifiedPredatorEramBase(memory, model, out _, out _))
            return true;

        return false;
    }

    /// <summary>
    /// Resolve the ERAM SystemMemory base used for Predator Quanta field layout (ACTP, fans, PL*).
    /// </summary>
    public static bool TryResolveVerifiedPredatorEramBase(
        IPhysicalMemoryByteAccess memory,
        string? model,
        out ulong eramBase,
        out string evidence)
    {
        if (AcerEramRegion.TryResolve(memory, out ulong resolved, out string discEvidence) &&
            AcerErm4Table.HasPredatorSignature(memory, resolved - 0x100UL))
        {
            eramBase = resolved;
            evidence = $"{discEvidence}; Predator ERM4 signature verified at 0x{resolved - 0x100UL:X8}";
            return true;
        }

        if (!string.IsNullOrWhiteSpace(model) &&
            model.Contains("PHN16S-71", StringComparison.OrdinalIgnoreCase) &&
            AcerErm4Table.HasPredatorSignature(memory, AcerErm4Table.Phn16s71Base))
        {
            eramBase = Phn16s71EramBase;
            evidence = "PHN16S-71 model hint + catalog ERAM 0xFE800500 with Predator signature";
            return true;
        }

        eramBase = 0;
        evidence = "Predator Quanta ERAM unverified";
        return false;
    }

    public static EcDiagnosticsSnapshot ReadSnapshot(PreySenseDriverBackend? backend, string? model)
    {
        if (backend is null || !backend.IsInitialized)
            return EmptySnapshot();

        bool eramSupported = TryResolveVerifiedPredatorEramBase(backend, model, out ulong eramBase, out _);

        bool? vgaf = null;
        bool? umas = null;
        byte? rawActp = null;
        int? adapterWatts = null;
        int? fwCalcAdapterWatts = null;
        int? chargerInputCurrent = null;
        double? ecPl1 = null;
        double? ecPl2 = null;
        int? platform08C2 = null;
        int? platform08C4 = null;
        int? platform08C6 = null;
        int? hybrid05A4 = null;
        int? fanStage = null;
        int? cpuTempC = null;
        int? gpuTempC = null;
        int? cpuFanRpm = null;
        int? gpuFanRpm = null;
        double? batTempC = null;
        int? batMv = null;
        int? batMa = null;
        var cellMvs = new List<int>(4);
        bool? hybridThrottle = null;
        string? chipId = null;
        var mechanisms = new List<string>(2);

        if (backend.TryReadIteEcChipId(out ushort id, out _, out _))
            chipId = $"ITE IT{id:X4} (0x{id:X4})";

        if (eramSupported)
        {
            mechanisms.Add($"ERAM MMIO (0x{eramBase:X8})");

            if (TryReadThermalTelemetryEram(backend, model, out var thermal))
            {
                vgaf = thermal.DgpuActive;
                cpuTempC = thermal.CpuTempC;
                gpuTempC = thermal.GpuTempC;
                fanStage = thermal.FanStage;
                cpuFanRpm = thermal.CpuRpm;
                gpuFanRpm = thermal.GpuRpm;
            }
            else if (backend.ReadPhysicalByte(eramBase + EramFlagsOffset, out byte flags))
            {
                vgaf = (flags & VgafBit) != 0;
                umas = (flags & 0x40) != 0;
            }

            if (umas is null && backend.ReadPhysicalByte(eramBase + EramFlagsOffset, out byte flags2))
                umas = (flags2 & 0x40) != 0;

            if (backend.ReadPhysicalByte(eramBase + EramActpOffset, out byte actp))
            {
                rawActp = actp;
                adapterWatts = DecodeAdapterWattageFromActp(actp);
            }

            if (TryReadEramUInt16Be(backend, eramBase + EramPl1Offset, out ushort rawPl1))
                ecPl1 = Math.Round(rawPl1 * 0.125, 1);

            if (TryReadEramUInt16Be(backend, eramBase + EramPl2Offset, out ushort rawPl2))
                ecPl2 = Math.Round(rawPl2 * 0.125, 1);

            // Hybrid / ACTP PECI staging live in ERAM (read-only diagnostics; do not write).
            if (TryReadEramUInt16Be(backend, eramBase + EramHybridPeciLimitOffset, out ushort raw05A4) && raw05A4 > 0)
                hybrid05A4 = raw05A4;

            if (TryReadEramUInt16Le(backend, eramBase + EramBatteryTempOffset, out ushort rawTemp))
            {
                double tempC = rawTemp / 10.0 - 273.15;
                if (tempC is >= -20.0 and <= 100.0)
                    batTempC = Math.Round(tempC, 1);
            }

            if (TryReadEramUInt16Le(backend, eramBase + EramBatteryVoltageOffset, out ushort rawMv) && rawMv > 0)
                batMv = rawMv;

            if (TryReadEramUInt16Le(backend, eramBase + EramBatteryCurrentOffset, out ushort rawMa))
                batMa = unchecked((short)rawMa);

            for (int i = 0; i < 4; i++)
            {
                if (TryReadEramUInt16Le(backend, eramBase + (ulong)(EramCell1Offset + i * 2), out ushort cellMv) && cellMv > 0)
                    cellMvs.Add(cellMv);
            }

            // EC2I reads for registers outside ERAM MMIO (Predator Quanta layout).
            if (chipId is not null)
            {
                mechanisms.Add("ITE EC2I");

                if (backend.TryReadIteEcXramByte(XramHybridThrottle, out byte xram13c, out _))
                    hybridThrottle = (xram13c & HybridThrottleBit) != 0;

                byte[] wBytes = new byte[2];
                if (backend.TryReadIteEcXramBytes(XramAdapterWattage, wBytes, out _))
                {
                    int w = (wBytes[0] << 8) | wBytes[1];
                    if (w is > 0 and <= 1000)
                        fwCalcAdapterWatts = w;
                }

                // Charger InputCurrent staging register (firmware table units; not proven electrical amps).
                if (backend.TryReadIteEcXramBytes(XramChargerInputCurrent, wBytes, out _))
                    chargerInputCurrent = wBytes[0] | (wBytes[1] << 8);

                // Platform PECI staging (0.125 W BE). Read-only — host MSR 0x65C may not follow.
                if (backend.TryReadIteEcXramBytes(XramPlatformPeci08C2, wBytes, out _))
                {
                    int raw = (wBytes[0] << 8) | wBytes[1];
                    if (raw > 0) platform08C2 = raw;
                }
                if (backend.TryReadIteEcXramBytes(XramPlatformPeci08C4, wBytes, out _))
                {
                    int raw = (wBytes[0] << 8) | wBytes[1];
                    if (raw > 0) platform08C4 = raw;
                }
                if (backend.TryReadIteEcXramBytes(XramPlatformPeci08C6, wBytes, out _))
                {
                    int raw = (wBytes[0] << 8) | wBytes[1];
                    if (raw > 0) platform08C6 = raw;
                }
            }
        }

        return new EcDiagnosticsSnapshot(
            VgafDgpuActive: vgaf,
            UmasFlag: umas,
            RawActpCode: rawActp,
            AdapterWattageWatts: adapterWatts,
            FirmwareCalculatedAdapterWatts: fwCalcAdapterWatts,
            ChargerInputCurrentRegister: chargerInputCurrent,
            EcRequestedPl1Watts: ecPl1,
            EcRequestedPl2Watts: ecPl2,
            PlatformPeciLimit08C2Raw: platform08C2,
            PlatformPeciLimit08C4Raw: platform08C4,
            PlatformPeciLimit08C6Raw: platform08C6,
            HybridPeciLimit05A4Raw: hybrid05A4,
            HybridPowerThrottled: hybridThrottle,
            ActiveFanStage: fanStage,
            CpuTemperatureC: cpuTempC,
            GpuTemperatureC: gpuTempC,
            CpuFanRpm: cpuFanRpm,
            GpuFanRpm: gpuFanRpm,
            BatteryTemperatureC: batTempC,
            BatteryVoltageMv: batMv,
            BatteryCurrentMa: batMa,
            BatteryCellVoltagesMv: cellMvs,
            EcChipId: chipId,
            AccessMechanism: mechanisms.Count > 0 ? string.Join(" + ", mechanisms) : null,
            BacklightRegisters: TryReadBacklightRegisters(backend, model, eramSupported));
    }

    private static EcDiagnosticsSnapshot EmptySnapshot() =>
        new(BatteryCellVoltagesMv: Array.Empty<int>());

    /// <summary>
    /// Reads CTMP/GTMP/fan RPMs/stage from verified Predator ERAM in one coherent pass.
    /// GTMP is only returned when VGAF indicates the dGPU is active (otherwise EC zeroes it).
    /// </summary>
    public static bool TryReadThermalTelemetryEram(
        IPhysicalMemoryByteAccess? memory,
        string? model,
        out EcThermalTelemetry telemetry)
    {
        telemetry = default;
        if (memory is null || !TryResolveVerifiedPredatorEramBase(memory, model, out ulong eramBase, out _))
            return false;

        if (!memory.ReadPhysicalByte(eramBase + EramFlagsOffset, out byte flags))
            return false;

        bool dgpuActive = (flags & VgafBit) != 0;
        int? cpuTemp = null;
        int? gpuTemp = null;
        int? stage = null;
        int? cpuRpm = null;
        int? gpuRpm = null;

        if (memory.ReadPhysicalByte(eramBase + EramCpuTempOffset, out byte ctmp) && ctmp is > 0 and <= 125)
            cpuTemp = ctmp;

        if (dgpuActive &&
            memory.ReadPhysicalByte(eramBase + EramGpuTempOffset, out byte gtmp) &&
            gtmp is > 0 and <= 125)
            gpuTemp = gtmp;

        if (memory.ReadPhysicalByte(eramBase + EramFanStageOffset, out byte rawStage) && rawStage <= 11)
            stage = rawStage;

        if (TryReadEramUInt16Be(memory, eramBase + EramCpuFanRpmOffset, out ushort rawCpuRpm) && rawCpuRpm <= 15000)
            cpuRpm = rawCpuRpm;

        if (TryReadEramUInt16Be(memory, eramBase + EramGpuFanRpmOffset, out ushort rawGpuRpm) && rawGpuRpm <= 15000)
            gpuRpm = rawGpuRpm;

        if (cpuTemp is null && cpuRpm is null && gpuRpm is null)
            return false;

        telemetry = new EcThermalTelemetry(cpuTemp, gpuTemp, cpuRpm, gpuRpm, stage, dgpuActive);
        return true;
    }

    public static bool TryReadFanRpmsEram(IPhysicalMemoryByteAccess? memory, string? model, out int cpuRpm, out int gpuRpm)
    {
        cpuRpm = -1;
        gpuRpm = -1;
        if (!TryReadThermalTelemetryEram(memory, model, out var thermal) ||
            thermal.CpuRpm is null ||
            thermal.GpuRpm is null)
            return false;

        cpuRpm = thermal.CpuRpm.Value;
        gpuRpm = thermal.GpuRpm.Value;
        return true;
    }

    public static EcBacklightRegisters? TryReadBacklightRegisters(
        PreySenseDriverBackend? backend,
        string? model,
        bool? eramSupportedOverride = null)
    {
        if (backend is null || !backend.IsInitialized)
            return null;

        bool resolved = TryResolveVerifiedPredatorEramBase(backend, model, out ulong eramBase, out _);
        bool eramSupported = eramSupportedOverride ?? resolved;
        if (!eramSupported)
            return null;
        if (!resolved)
            eramBase = Phn16s71EramBase;

        if (!backend.ReadPhysicalByte(eramBase + EramBacklightFlagsOffset, out byte kbdFlags) ||
            !backend.ReadPhysicalByte(eramBase + EramBacklightTimeoutOffset, out byte kbdTimeout) ||
            !backend.ReadPhysicalByte(eramBase + EramWakeFlagsOffset, out byte wakeFlags))
            return null;

        if (!backend.TryReadIteEcXramByte(XramBacklightStep, out byte step, out _) ||
            !backend.TryReadIteEcXramByte(XramBacklightPwm, out byte pwm, out _) ||
            !backend.TryReadIteEcXramByte(XramBacklightCountdown, out byte countdown, out _))
            return null;

        return new EcBacklightRegisters(
            EnabledFlag: (kbdFlags & 0x01) != 0,
            ActiveFlag: (kbdFlags & 0x02) != 0,
            BrightnessStep: step,
            PwmBrightnessPercent: pwm,
            ConfiguredTimeoutSeconds: kbdTimeout,
            RemainingCountdownSeconds: countdown,
            WakeReloadFlag: (wakeFlags & 0x08) != 0);
    }

    public static double? TryReadBatteryTemperatureC(IPhysicalMemoryByteAccess? memory, string? model)
    {
        if (memory is null || !TryResolveVerifiedPredatorEramBase(memory, model, out ulong eramBase, out _))
            return null;

        if (!TryReadEramUInt16Le(memory, eramBase + EramBatteryTempOffset, out ushort rawTemp))
            return null;

        double tempC = rawTemp / 10.0 - 273.15;
        return tempC is >= -20.0 and <= 100.0 ? Math.Round(tempC, 1) : null;
    }

    public static bool? TryReadHybridPowerThrottled(PreySenseDriverBackend? backend, string? model = null)
    {
        if (backend is null || !backend.IsInitialized || !IsPhn16s71EramSupported(backend, model))
            return null;

        return backend.TryReadIteEcXramByte(XramHybridThrottle, out byte val, out _)
            ? (val & HybridThrottleBit) != 0
            : null;
    }

    internal static bool TryReadEramUInt16Be(IPhysicalMemoryByteAccess memory, ulong address, out ushort value)
    {
        value = 0;
        for (int attempt = 0; attempt < 3; attempt++)
        {
            if (!memory.ReadPhysicalByte(address, out byte hi1) ||
                !memory.ReadPhysicalByte(address + 1, out byte lo1) ||
                !memory.ReadPhysicalByte(address, out byte hi2) ||
                !memory.ReadPhysicalByte(address + 1, out byte lo2))
                return false;

            if (hi1 == hi2 && lo1 == lo2)
            {
                value = (ushort)((hi1 << 8) | lo1);
                return true;
            }
        }
        return false;
    }

    internal static bool TryReadEramUInt16Le(IPhysicalMemoryByteAccess memory, ulong address, out ushort value)
    {
        value = 0;
        for (int attempt = 0; attempt < 3; attempt++)
        {
            if (!memory.ReadPhysicalByte(address, out byte lo1) ||
                !memory.ReadPhysicalByte(address + 1, out byte hi1) ||
                !memory.ReadPhysicalByte(address, out byte lo2) ||
                !memory.ReadPhysicalByte(address + 1, out byte hi2))
                return false;

            if (lo1 == lo2 && hi1 == hi2)
            {
                value = (ushort)(lo1 | (hi1 << 8));
                return true;
            }
        }
        return false;
    }

    private static string? ExtractChipId(string detail)
    {
        int idx = detail.IndexOf("chip=0x", StringComparison.OrdinalIgnoreCase);
        if (idx < 0) return null;
        int start = idx + 5;
        int end = detail.IndexOf(' ', start);
        return end > start ? detail[start..end] : detail[start..];
    }
}
