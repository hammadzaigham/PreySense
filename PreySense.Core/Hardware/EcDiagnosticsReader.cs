using System;
using System.Collections.Generic;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Core.Hardware;

public sealed record EcBacklightRegisters(
    bool EnabledFlag,
    bool ActiveFlag,
    int BrightnessStep,
    int PwmBrightnessPercent,
    int ConfiguredTimeoutSeconds,
    int RemainingCountdownSeconds,
    bool WakeReloadFlag);

public enum EramPowerReadingStatus
{
    Unavailable = 0,
    Valid = 1,
    OutOfRange = 2
}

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
    EcBacklightRegisters? BacklightRegisters = null,
    EcPowerInletTelemetry? PowerInlet = null,
    ushort? EcRequestedPl1Raw = null,
    ushort? EcRequestedPl2Raw = null,
    EramPowerReadingStatus EcRequestedPl1Status = EramPowerReadingStatus.Unavailable,
    EramPowerReadingStatus EcRequestedPl2Status = EramPowerReadingStatus.Unavailable);

/// <summary>
/// Strictly read-only ACTP diagnostic probe for Predator ZPC EC platforms (e.g. PH16-73 / Emira_ARX).
/// Captures live ERAM ACTP raw code, boot/policy wattage (XRAM 0x012E), charger staging (XRAM 0x05DE),
/// and EUBC power-inlet status without decoding unverified wattage tables or enabling writes.
/// </summary>
public sealed record ReadOnlyActpDiagnosticSnapshot(
    string ModelId,
    string PlatformName,
    ulong ActpPhysicalAddress,
    byte? RawActpCode,
    int? BootPolicyAdapterWatts,
    int? ChargerInputCurrentRegister,
    EcPowerInletTelemetry? PowerInlet,
    bool IsWritable,
    string Status);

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
    // Boot/EC policy rating, separate from the live ACTP preset and the physical adapter.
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
    public const double MinPlausibleEramPowerWatts = 5.0;
    public const double MaxPlausibleEramPowerWatts = 500.0;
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
    /// <summary>EUBC is SystemMemory at ERAM-0x500+0xB00 (PHN16S-71: 0xFE800B00).</summary>
    public const ulong EubcOffsetFromEram = 0x600UL;
    private const byte EubcPd0Status = 0x16;
    private const byte EubcPd1Status = 0x27;
    private const byte EubcPort0Current = 0x40;
    private const byte EubcPort1Current = 0x42;
    private const byte EubcPort0Voltage = 0x44;
    private const byte EubcPort1Voltage = 0x46;
    private const byte EubcTcp0 = 0x48;
    private const byte EubcTcp1 = 0x49;
    private const byte EubcSourceMirror = 0x4A;
    private const byte EubcDecisionTrace = 0x4C;
    private const byte EubcActiveSource = 0x4D;

    public static int? DecodeAdapterWattageFromActp(byte actp) =>
        AdapterPowerLimitService.DecodePhn16s71ActpWatts(actp);

    internal static (byte? Code, int? Watts) ReadActpDiagnostic(
        IPhysicalMemoryByteAccess memory, ulong eramBase, string? model)
    {
        if (!memory.ReadPhysicalByte(eramBase + EramActpOffset, out byte code))
            return (null, null);

        // Only decode ACTP -> watts on models with a verified Quanta ACTP preset table (e.g. PHN16S-71).
        // Unverified Predator platforms (e.g. PHN16-71 Compass, PH16-73 Emira_ARX / ZPC EC 1.05)
        // preserve the raw ACTP byte without asserting PHN16S-71 wattage semantics.
        bool verifiedDecode = AdapterPowerLimitService.HasVerifiedQuantaActpDecode(model);
        return (code, verifiedDecode ? DecodeAdapterWattageFromActp(code) : null);
    }

    /// <summary>
    /// Strictly read-only ZPC ACTP diagnostic probe for models with a registered
    /// <see cref="ReadOnlyActpDiagnosticProfile"/> (e.g. Predator PH16-73 / Emira_ARX).
    /// Reports live ERAM ACTP raw code, XRAM boot policy (0x012E), charger staging (0x05DE),
    /// and EUBC inlet status without decoding unverified wattage tables or enabling writes.
    /// </summary>
    public static bool TryReadZpcActpDiagnostic(
        PreySenseDriverBackend? backend,
        string? model,
        out ReadOnlyActpDiagnosticSnapshot snapshot, ReadOnlyActpDiagnosticProfile? descriptor = null)
    {
        if (backend is null || !backend.IsInitialized)
        {
            snapshot = null!;
            return false;
        }

        return TryReadZpcActpDiagnostic(
            backend,
            model,
            readXramBe16: addr =>
            {
                byte[] buf = new byte[2];
                return backend.TryReadIteEcXramBytes(addr, buf, out _)
                    ? (true, (ushort)((buf[0] << 8) | buf[1]))
                    : (false, (ushort)0);
            },
            readXramLe16: addr =>
            {
                byte[] buf = new byte[2];
                return backend.TryReadIteEcXramBytes(addr, buf, out _)
                    ? (true, (ushort)(buf[0] | (buf[1] << 8)))
                    : (false, (ushort)0);
            },
            out snapshot, descriptor);
    }

    public static bool TryReadZpcActpDiagnostic(
        IPhysicalMemoryByteAccess? memory,
        string? model,
        Func<ushort, (bool Ok, ushort Value)>? readXramBe16,
        Func<ushort, (bool Ok, ushort Value)>? readXramLe16,
        out ReadOnlyActpDiagnosticSnapshot snapshot, ReadOnlyActpDiagnosticProfile? descriptor = null)
    {
        snapshot = null!;
        if (memory is null ||
            (descriptor is null && !AdapterPowerLimitService.TryGetReadOnlyDiagnosticProfile(model, out descriptor)) ||
            !TryResolveVerifiedPredatorEramBase(memory, model, out ulong eramBase, out _) || (descriptor == AdapterPowerLimitService.MacanActpProfile && eramBase != descriptor.EramBaseAddress))
        {
            return false;
        }

        var profile = descriptor;
        ulong actpAddress = eramBase + EramActpOffset;
        byte? rawActp = memory.ReadPhysicalByte(actpAddress, out byte code) ? code : null;

        int? bootPolicyWatts = null;
        if (readXramBe16 is not null)
        {
            var (ok, val) = readXramBe16(profile.BootPolicyWattageXramAddress);
            if (ok && val is > 0 and <= 1000)
                bootPolicyWatts = val;
        }

        int? chargerStaging = null;
        if (readXramLe16 is not null)
        {
            var (ok, val) = readXramLe16(profile.ChargerInputCurrentXramAddress);
            if (ok)
                chargerStaging = val;
        }

        EcPowerInletTelemetry? inlet = TryReadPowerInletTelemetry(memory, model, out var parsedInlet)
            ? parsedInlet
            : null;

        string actpText = rawActp is byte rc ? $"0x{rc:X2} (unverified decode)" : "unread";
        string bootText = bootPolicyWatts is int bw ? $"{bw} W" : "unread";
        string chargerText = chargerStaging is int cs ? $"{cs}" : "unread";
        string inletText = inlet is { Supported: true } supportedInlet
            ? EcPowerInletTelemetrySelection.FormatInletLabel(supportedInlet.Inlet, supportedInlet.Contract)
            : "unavailable";

        snapshot = new ReadOnlyActpDiagnosticSnapshot(
            ModelId: profile.ModelId,
            PlatformName: profile.PlatformName,
            ActpPhysicalAddress: actpAddress,
            RawActpCode: rawActp,
            BootPolicyAdapterWatts: bootPolicyWatts,
            ChargerInputCurrentRegister: chargerStaging,
            PowerInlet: inlet,
            IsWritable: false,
            Status: $"Read-only ({profile.PlatformName}): ACTP@0x{actpAddress:X8}={actpText}, boot policy 0x{profile.BootPolicyWattageXramAddress:X4}={bootText}, charger 0x{profile.ChargerInputCurrentXramAddress:X4}={chargerText}, inlet={inletText}; writes disabled.");
        return true;
    }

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

    private sealed record VerifiedEramCacheEntry(ulong EramBase, string Evidence, string? ModelHint);

    private static readonly object VerifiedEramCacheGate = new();
    private static System.Runtime.CompilerServices.ConditionalWeakTable<IPhysicalMemoryByteAccess, VerifiedEramCacheEntry> _verifiedEramCache = new();

    internal static void ResetVerifiedEramCache()
    {
        lock (VerifiedEramCacheGate)
            _verifiedEramCache = new();
    }

    /// <summary>
    /// Resolve the ERAM SystemMemory base used for Predator Quanta field layout (ACTP, fans, PL*).
    /// Positive verified results are cached per memory backend (reset with <see cref="AcerEramRegion.Reset"/>)
    /// to avoid re-reading the 8-byte ERM4 "Predator" signature on every telemetry tick.
    /// </summary>
    public static bool TryResolveVerifiedPredatorEramBase(
        IPhysicalMemoryByteAccess memory,
        string? model,
        out ulong eramBase,
        out string evidence)
    {
        lock (VerifiedEramCacheGate)
        {
            if (_verifiedEramCache.TryGetValue(memory, out var cached) &&
                (cached.ModelHint is null || string.Equals(cached.ModelHint, model, StringComparison.OrdinalIgnoreCase)))
            {
                eramBase = cached.EramBase;
                evidence = cached.Evidence;
                return true;
            }
        }

        if (AcerEramRegion.TryResolve(memory, out ulong resolved, out string discEvidence) &&
            AcerErm4Table.HasPredatorSignature(memory, resolved - 0x100UL))
        {
            eramBase = resolved;
            evidence = $"{discEvidence}; Predator ERM4 signature verified at 0x{resolved - 0x100UL:X8}";
            lock (VerifiedEramCacheGate)
                _verifiedEramCache.AddOrUpdate(memory, new VerifiedEramCacheEntry(eramBase, evidence, ModelHint: null));
            return true;
        }

        if (!string.IsNullOrWhiteSpace(model) &&
            model.Contains("PHN16S-71", StringComparison.OrdinalIgnoreCase) &&
            AcerErm4Table.HasPredatorSignature(memory, AcerErm4Table.Phn16s71Base))
        {
            eramBase = Phn16s71EramBase;
            evidence = "PHN16S-71 model hint + catalog ERAM 0xFE800500 with Predator signature";
            lock (VerifiedEramCacheGate)
                _verifiedEramCache.AddOrUpdate(memory, new VerifiedEramCacheEntry(eramBase, evidence, ModelHint: model));
            return true;
        }

        if (AdapterPowerLimitService.TryGetReadOnlyDiagnosticProfile(model, out var roProfile) &&
            AcerErm4Table.HasPredatorSignature(memory, roProfile.EramBaseAddress - 0x100UL))
        {
            eramBase = roProfile.EramBaseAddress;
            evidence = $"{roProfile.ModelId} read-only diagnostic hint + catalog ERAM 0x{roProfile.EramBaseAddress:X8} with Predator signature";
            lock (VerifiedEramCacheGate)
                _verifiedEramCache.AddOrUpdate(memory, new VerifiedEramCacheEntry(eramBase, evidence, ModelHint: model));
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
        ushort? ecPl1Raw = null;
        ushort? ecPl2Raw = null;
        EramPowerReadingStatus ecPl1Status = EramPowerReadingStatus.Unavailable;
        EramPowerReadingStatus ecPl2Status = EramPowerReadingStatus.Unavailable;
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

            (rawActp, adapterWatts) = ReadActpDiagnostic(backend, eramBase, model);

            ecPl1Raw = TryReadEramUInt16Be(backend, eramBase + EramPl1Offset, out ushort rawPl1) ? rawPl1 : null;
            ecPl1Status = TryDecodeEramPowerWatts(ecPl1Raw, out ecPl1);

            ecPl2Raw = TryReadEramUInt16Be(backend, eramBase + EramPl2Offset, out ushort rawPl2) ? rawPl2 : null;
            ecPl2Status = TryDecodeEramPowerWatts(ecPl2Raw, out ecPl2);

            // Hybrid / ACTP PECI staging live in ERAM (read-only diagnostics; do not write).
            if (TryReadEramUInt16Be(backend, eramBase + EramHybridPeciLimitOffset, out ushort raw05A4) && raw05A4 > 0)
                hybrid05A4 = raw05A4;

            (batTempC, batMv, batMa) = ReadBatteryBlock(backend, eramBase, cellMvs);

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

        EcPowerInletTelemetry? powerInlet = null;
        if (TryReadPowerInletTelemetry(backend, model, out var inlet))
            powerInlet = inlet;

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
            BacklightRegisters: TryReadBacklightRegisters(backend, model, eramSupported),
            PowerInlet: powerInlet,
            EcRequestedPl1Raw: ecPl1Raw,
            EcRequestedPl2Raw: ecPl2Raw,
            EcRequestedPl1Status: ecPl1Status,
            EcRequestedPl2Status: ecPl2Status);
    }

    /// <summary>
    /// Read-only Predator EUBC power-inlet / USB-C Fixed Supply snapshot.
    /// Gated to verified Predator ERAM; other Acer layouts return false.
    /// </summary>
    public static bool TryReadPowerInletTelemetry(
        IPhysicalMemoryByteAccess? memory,
        string? model,
        out EcPowerInletTelemetry telemetry)
    {
        telemetry = EcPowerInletTelemetry.Unsupported("Predator EUBC power-inlet telemetry unavailable");
        if (memory is null || !TryResolveVerifiedPredatorEramBase(memory, model, out ulong eramBase, out _))
            return false;

        ulong eubcBase = eramBase + EubcOffsetFromEram;
        if (!TryReadEubcByte(memory, eubcBase, EubcActiveSource, out byte source) ||
            !TryReadEubcByte(memory, eubcBase, EubcSourceMirror, out byte mirror) ||
            !TryReadEubcByte(memory, eubcBase, EubcDecisionTrace, out byte trace) ||
            !TryReadEubcByte(memory, eubcBase, EubcPd0Status, out byte pd0) ||
            !TryReadEubcByte(memory, eubcBase, EubcPd1Status, out byte pd1) ||
            !TryReadEubcByte(memory, eubcBase, EubcTcp0, out byte tcp0) ||
            !TryReadEubcByte(memory, eubcBase, EubcTcp1, out byte tcp1) ||
            !TryReadEubcBe16(memory, eubcBase, EubcPort0Current, out ushort i0) ||
            !TryReadEubcBe16(memory, eubcBase, EubcPort0Voltage, out ushort v0) ||
            !TryReadEubcBe16(memory, eubcBase, EubcPort1Current, out ushort i1) ||
            !TryReadEubcBe16(memory, eubcBase, EubcPort1Voltage, out ushort v1))
        {
            telemetry = EcPowerInletTelemetry.Unsupported("EUBC power-inlet registers unread");
            return false;
        }

        telemetry = EcPowerInletTelemetrySelection.Assemble(
            source, mirror, trace, pd0, pd1, i0, v0, i1, v1, tcp0, tcp1);
        return true;
    }

    private static bool TryReadEubcByte(IPhysicalMemoryByteAccess memory, ulong eubcBase, byte offset, out byte value) =>
        memory.ReadPhysicalByte(eubcBase + offset, out value);

    private static bool TryReadEubcBe16(IPhysicalMemoryByteAccess memory, ulong eubcBase, byte offset, out ushort value)
    {
        value = 0;
        if (!memory.ReadPhysicalByte(eubcBase + offset, out byte hi) ||
            !memory.ReadPhysicalByte(eubcBase + offset + 1UL, out byte lo))
            return false;
        value = (ushort)((hi << 8) | lo);
        return true;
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

    /// <summary>Reads Macan's independently observed GTMP without interpreting VGAF as GPU power state.</summary>
    public static bool TryReadMacanGpuTemperature(
        IPhysicalMemoryByteAccess? memory, FanReferenceIdentity? identity, out int? temperature)
    {
        const ulong macanEramBase = 0xFE800500;
        temperature = null;
        if (memory is null || !MacanFanReference.Matches(identity) ||
            !AcerErm4Table.HasPredatorSignature(memory, macanEramBase - 0x100))
            return false;

        if (memory.ReadPhysicalByte(macanEramBase + EramGpuTempOffset, out byte value) && value is > 0 and <= 125)
            temperature = value;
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

        return ReadBatteryTemperature(memory, eramBase);
    }

    public static (double? TemperatureC, int? VoltageMv, int? CurrentMa, IReadOnlyList<int> CellsMv)
        ReadBatteryDetails(IPhysicalMemoryByteAccess? memory, string? model)
    {
        if (memory is null || !TryResolveVerifiedPredatorEramBase(memory, model, out ulong eramBase, out _))
            return (null, null, null, []);
        var cells = new List<int>(4);
        var (temp, voltage, current) = ReadBatteryBlock(memory, eramBase, cells);
        return (temp, voltage, current, cells);
    }

    private static (double? Temp, int? Voltage, int? Current) ReadBatteryBlock(
        IPhysicalMemoryByteAccess memory, ulong eramBase, List<int> cells)
    {
        int? voltage = TryReadEramUInt16Le(memory, eramBase + EramBatteryVoltageOffset, out ushort mv) && mv is >= 1000 and <= 30000 ? mv : null;
        int? current = voltage.HasValue && TryReadEramUInt16Le(memory, eramBase + EramBatteryCurrentOffset, out ushort ma)
            ? unchecked((short)ma) : null;
        for (int i = 0; i < 4; i++)
            if (TryReadEramUInt16Le(memory, eramBase + (ulong)(EramCell1Offset + i * 2), out ushort cell) && cell is >= 1500 and <= 5000)
                cells.Add(cell);
        return (ReadBatteryTemperature(memory, eramBase), voltage, current);
    }

    private static double? ReadBatteryTemperature(IPhysicalMemoryByteAccess memory, ulong eramBase)
    {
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

    public static EramPowerReadingStatus TryDecodeEramPowerWatts(ushort? rawWord, out double? watts)
    {
        if (rawWord is not ushort raw)
        {
            watts = null;
            return EramPowerReadingStatus.Unavailable;
        }

        double decoded = Math.Round(raw * 0.125, 1);
        if (decoded is < MinPlausibleEramPowerWatts or > MaxPlausibleEramPowerWatts)
        {
            watts = null;
            return EramPowerReadingStatus.OutOfRange;
        }

        watts = decoded;
        return EramPowerReadingStatus.Valid;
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
