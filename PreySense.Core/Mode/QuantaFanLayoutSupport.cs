using System.Buffers.Binary;
using PreySense.Core.Hardware;

namespace PreySense.Mode;

/// <summary>
/// Shared Quanta ITE IT5570 EC fan-table registers backed by <see cref="HardwareDefinitions"/>.
/// </summary>
internal static class QuantaEcFanRegisters
{
    public const ushort TableBaseAddress = HardwareDefinitions.Xram.FanTableBase;
    public const ushort VariantSelectorAddress = HardwareDefinitions.Xram.VariantSelector;
    public const ushort GpuStageAddress = 0x054F;
    public const ushort FanmAddress = HardwareDefinitions.Xram.Fanm;
    public const ushort StageAddress = HardwareDefinitions.Xram.Stage;
    public const ushort LoadedSlotAddress = HardwareDefinitions.Xram.LoadedSlot;
    public const ushort ExpectedChipId = 0x5570;
    public const int SnapshotSizeBytes = NativeFanTableLayout.StandardSnapshotLength;
}

/// <summary>
/// Canonical WMI performance mode display names shared across fan references and resolvers.
/// </summary>
internal static class WmiFanModeMapping
{
    public static string FormatName(byte wmiMode) => wmiMode switch
    {
        0x00 => "Quiet",
        0x01 => "Balanced",
        0x04 => "Performance",
        0x05 => "Turbo",
        0x06 => "Eco",
        _ => $"Mode 0x{wmiMode:X2}"
    };
}

/// <summary>
/// Parameterized mapping between WMI performance modes and firmware <c>FANM</c> / ROM slot indices.
/// </summary>
internal sealed class QuantaFanSlotMapping
{
    /// <summary>Turbo(5)=0, Performance(4)=1, Balanced(1)=2, Quiet(0)=3, Eco(6)=4 (Neo16S, Macan, ZPD).</summary>
    public static QuantaFanSlotMapping Standard { get; } = new(
        turboSlot: 0, performanceSlot: 1, balancedSlot: 2, quietSlot: 3, ecoSlot: 4);

    /// <summary>Balanced(1)=0, Quiet(0)=1, Performance(4)=2, Turbo(5)=3, Eco(6)=4 (Compass ZGRJ, Discovery ZGRB-E).</summary>
    public static QuantaFanSlotMapping BalancedFirst { get; } = new(
        balancedSlot: 0, quietSlot: 1, performanceSlot: 2, turboSlot: 3, ecoSlot: 4);

    private readonly byte[] _wmiBySlot;
    private readonly int _quietSlot;
    private readonly int _balancedSlot;
    private readonly int _performanceSlot;
    private readonly int _turboSlot;
    private readonly int _ecoSlot;

    private QuantaFanSlotMapping(int quietSlot, int balancedSlot, int performanceSlot, int turboSlot, int ecoSlot)
    {
        _quietSlot = quietSlot;
        _balancedSlot = balancedSlot;
        _performanceSlot = performanceSlot;
        _turboSlot = turboSlot;
        _ecoSlot = ecoSlot;
        _wmiBySlot = new byte[5];
        _wmiBySlot[quietSlot] = 0x00;
        _wmiBySlot[balancedSlot] = 0x01;
        _wmiBySlot[performanceSlot] = 0x04;
        _wmiBySlot[turboSlot] = 0x05;
        _wmiBySlot[ecoSlot] = 0x06;
    }

    public bool TryGetSlot(byte wmiMode, out int slot)
    {
        slot = wmiMode switch
        {
            0x00 => _quietSlot,
            0x01 => _balancedSlot,
            0x04 => _performanceSlot,
            0x05 => _turboSlot,
            0x06 => _ecoSlot,
            _ => -1
        };
        return slot >= 0;
    }

    public bool TryGetSlot(byte wmiMode, out byte slot)
    {
        if (TryGetSlot(wmiMode, out int index))
        {
            slot = (byte)index;
            return true;
        }
        slot = 0;
        return false;
    }

    public int GetSlotOrThrow(byte wmiMode) =>
        TryGetSlot(wmiMode, out int slot)
            ? slot
            : throw new ArgumentOutOfRangeException(nameof(wmiMode));

    public bool TryGetWmiMode(byte slot, out byte wmiMode)
    {
        if (slot < _wmiBySlot.Length)
        {
            wmiMode = _wmiBySlot[slot];
            return true;
        }
        wmiMode = 0;
        return false;
    }
}

/// <summary>
/// Shared binary encoder/decoder and rising-curve extractor for packed Quanta native EC fan tables.
/// </summary>
internal static class NativeFanTableBinaryCodec
{
    public static FactoryFanStage[] DecodeStages(
        ReadOnlySpan<byte> raw,
        int stageCount,
        int recordSize,
        bool hasFilterFlag,
        bool includeRawHex = true)
    {
        var stages = new FactoryFanStage[stageCount];
        for (int i = 0; i < stageCount; i++)
        {
            var row = raw.Slice(i * recordSize, recordSize);
            int filterFlag = hasFilterFlag && recordSize >= 11 ? row[10] : 0;
            stages[i] = new FactoryFanStage(
                i,
                row[1],
                row[2],
                row[3],
                row[4],
                row[5],
                BinaryPrimitives.ReadUInt16BigEndian(row[6..8]),
                BinaryPrimitives.ReadUInt16BigEndian(row[8..10]),
                filterFlag,
                includeRawHex ? Convert.ToHexStringLower(row) : string.Empty);
        }
        return stages;
    }

    public static byte[] EncodeStages(
        IReadOnlyList<FactoryFanStage> stages,
        int stageCount,
        int recordSize,
        int outputLength,
        bool writeFilterFlag)
    {
        byte[] bytes = new byte[outputLength];
        for (int i = 0; i < stageCount && i < stages.Count; i++)
        {
            var s = stages[i];
            var row = bytes.AsSpan(i * recordSize, recordSize);
            row[0] = (byte)i;
            row[1] = (byte)s.TransitionCounterRaw;
            row[2] = (byte)Math.Clamp(s.CpuRiseC, 0, FactoryFanReference.DisabledTransitionCelsius);
            row[3] = (byte)Math.Clamp(s.CpuFallC, 0, FactoryFanReference.DisabledTransitionCelsius);
            row[4] = (byte)Math.Clamp(s.GpuRiseC, 0, FactoryFanReference.DisabledTransitionCelsius);
            row[5] = (byte)Math.Clamp(s.GpuFallC, 0, FactoryFanReference.DisabledTransitionCelsius);
            BinaryPrimitives.WriteUInt16BigEndian(row[6..8], (ushort)Math.Clamp(s.CpuTargetRpm, 0, ushort.MaxValue));
            BinaryPrimitives.WriteUInt16BigEndian(row[8..10], (ushort)Math.Clamp(s.GpuTargetRpm, 0, ushort.MaxValue));
            if (writeFilterFlag && recordSize >= 11)
                row[10] = (byte)s.FilterFlagRaw;
        }
        return bytes;
    }

    public static (int[] Temperatures, int[] Targets, int LeadIn) BuildRisingCurve(
        IReadOnlyList<FactoryFanStage> stages,
        bool gpu)
    {
        var temperatures = new List<int>(Math.Max(0, stages.Count - 1));
        var targets = new List<int>(Math.Max(0, stages.Count - 1));
        for (int index = 0; index < stages.Count - 1; index++)
        {
            var stage = stages[index];
            int threshold = gpu ? stage.GpuRiseC : stage.CpuRiseC;
            if (threshold >= FactoryFanReference.DisabledTransitionCelsius)
                break;
            temperatures.Add(threshold);
            targets.Add(gpu ? stages[index + 1].GpuTargetRpm : stages[index + 1].CpuTargetRpm);
        }
        int leadIn = stages.Count > 0 ? (gpu ? stages[0].GpuTargetRpm : stages[0].CpuTargetRpm) : 0;
        return (temperatures.ToArray(), targets.ToArray(), leadIn);
    }
}

/// <summary>
/// Shared coherent EC XRAM double-read + before/after selector verification helper.
/// </summary>
internal static class QuantaEcSnapshotReader
{
    public delegate bool TryReadSelector<TSelector>(out TSelector selector, out string detail);

    public static bool TryReadCoherentSnapshot<TSelector>(
        PreySenseDriverBackend backend,
        ushort tableBaseAddress,
        int snapshotLength,
        TryReadSelector<TSelector> readSelectors,
        out TSelector selectors,
        out byte[] snapshot,
        out string detail)
    {
        selectors = default!;
        snapshot = [];

        if (!readSelectors(out TSelector before, out detail))
            return false;

        byte[] first = new byte[snapshotLength];
        byte[] second = new byte[snapshotLength];
        if (!backend.TryReadIteEcXramBytes(tableBaseAddress, first, out detail) ||
            !backend.TryReadIteEcXramBytes(tableBaseAddress, second, out detail))
            return false;

        if (!readSelectors(out TSelector after, out detail))
            return false;

        if (!EqualityComparer<TSelector>.Default.Equals(before, after) ||
            !first.AsSpan().SequenceEqual(second))
        {
            detail = "EC fan table or selectors changed during coherent capture.";
            return false;
        }

        selectors = before;
        snapshot = first;
        return true;
    }
}

/// <summary>
/// Shared identity, PECM/XRAM offset translation, and gated-diagnostic helpers for
/// Compal/ENE 8051 EC families with immutable ROM fan curves.
/// </summary>
internal static class Compal8051ReferenceHelper
{
    public static bool IsModel(string? value, string fullModel, string shortModel) =>
        value?.Trim() is { } model &&
        (model.Equals(fullModel, StringComparison.OrdinalIgnoreCase) ||
         model.Equals(shortModel, StringComparison.OrdinalIgnoreCase));

    public static bool MatchesBoard(string? boardProduct, params ReadOnlySpan<string> validAliases)
    {
        if (string.IsNullOrWhiteSpace(boardProduct))
            return true;

        string trimmed = boardProduct.Trim();
        foreach (string alias in validAliases)
        {
            if (trimmed.Equals(alias, StringComparison.OrdinalIgnoreCase))
                return true;
        }
        return false;
    }

    public static ushort MmioToXramAddress(ushort xramMappedBase, ushort mmioOffset) =>
        checked((ushort)(xramMappedBase + mmioOffset));

    public static ulong XramToMmioAddress(ulong pecmMmioBaseAddress, ushort mmioOffset) =>
        pecmMmioBaseAddress + mmioOffset;

    public static string BuildGatedDiagnosticReason(
        FanReferenceIdentity? identity,
        bool matched,
        string fullModel,
        string verifiedDetail,
        string unverifiedEcReason)
    {
        if (matched)
            return verifiedDetail;

        string ecLabel = string.IsNullOrWhiteSpace(identity?.EcVersion)
            ? "unknown"
            : identity.EcVersion.Trim();
        return $"{fullModel} (unverified EC version '{ecLabel}'; {unverifiedEcReason})";
    }
}
