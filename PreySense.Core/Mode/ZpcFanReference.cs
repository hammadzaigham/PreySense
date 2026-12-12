using System.Buffers.Binary;

namespace PreySense.Mode;

/// <summary>Offline reference for the ZPC EC 1.05 from the PH16-73 V1.53 capsule.</summary>
public static class ZpcFanReference
{
    public const int RecordSize = 11;
    public const int StageCount = 11;
    public const int TableSizeBytes = RecordSize * StageCount;
    public const int SnapshotSizeBytes = 132;
    public const int VerifiedTerminalCpuRpm = 6000;
    public const int VerifiedTerminalGpuRpm = 6100;
    public const ushort VariantSelectorAddress = 0x054E;
    public const ushort CpuStageAddress = 0x0555;
    public const ushort GpuStageAddress = 0x054F;
    public const string CapsuleSha256 = "7a563b8a69821cd8bf239fc31a4fd69e7ffbd09723158929d256827b626c56cd";

    public readonly record struct FanStages(int Cpu, int Gpu);

    /// <summary>Decode the ZPC CPU and GPU indices from the same coherent register sample.</summary>
    public static bool TryDecodeFanStages(byte cpuRegister, byte gpuRegister, out FanStages stages)
    {
        stages = default;
        if (cpuRegister >= StageCount || gpuRegister >= StageCount)
            return false;

        stages = new(cpuRegister, gpuRegister);
        return true;
    }

    public static bool IsModel(string? model) =>
        string.Equals(model?.Trim(), "Predator PH16-73", StringComparison.OrdinalIgnoreCase) ||
        string.Equals(model?.Trim(), "PH16-73", StringComparison.OrdinalIgnoreCase);

    public static bool Matches(FanReferenceIdentity? identity) =>
        IsModel(identity?.Model) && identity?.EcVersion?.Trim() is "1.05" or "1.5";

    internal static bool MatchesCachedBoost(FanReferenceIdentity identity) =>
        Matches(identity) &&
        string.Equals(identity.BoardProduct?.Trim(), "Emira_ARX", StringComparison.OrdinalIgnoreCase) &&
        string.Equals(identity.BiosVersion?.Trim().TrimStart('V', 'v'), "1.53", StringComparison.Ordinal);

    /// <summary>
    /// Maps a WMI performance mode to its live-verified ZPC <c>FANM</c> slot index.
    /// Only Turbo (<c>0x05</c> -> <c>FANM 0</c>) is confirmed by live PH16-73 captures;
    /// unverified modes return <see langword="false"/> instead of guessing from ROM slot order.
    /// </summary>
    public static bool TryGetVerifiedFanmForWmiMode(byte wmiMode, out byte fanm)
    {
        if (wmiMode == 0x05)
        {
            fanm = 0;
            return true;
        }
        fanm = 0;
        return false;
    }

    public static bool TryGetVerifiedFactoryTable(byte wmiMode, int variantBit, out ZpcFanTable? table, out byte fanm)
    {
        if (!TryGetVerifiedFanmForWmiMode(wmiMode, out fanm))
        {
            table = null;
            return false;
        }
        table = GetFactoryTable(fanm, variantBit);
        return true;
    }

    /// <summary>Identifies the observed mode by matching both complete reads against the selected ROM table.</summary>
    public static bool TryMatchFactoryCapture(byte wmiMode, byte fanm, int variantBit,
        ReadOnlySpan<byte> first, ReadOnlySpan<byte> second, out FactoryFanTable? table, bool zpd = false)
    {
        table = null;
        if (wmiMode is not (0x00 or 0x01 or 0x04 or 0x05 or 0x06) ||
            fanm > 4 || variantBit is < 0 or > 1 ||
            (zpd ? fanm != ZpdFanReference.GetExpectedFanm(wmiMode)
                 : TryGetVerifiedFanmForWmiMode(wmiMode, out byte knownFanm) && fanm != knownFanm) ||
            first.Length != SnapshotSizeBytes || !first.SequenceEqual(second))
            return false;

        var expected = zpd ? ZpdFanReference.GetFactoryTable(fanm, variantBit) : GetFactoryTable(fanm, variantBit);
        if (!first.SequenceEqual(ZpcFanTableCompiler.EncodeTable(expected, padToSnapshot132: true)))
            return false;

        table = expected.ToFactoryFanTable(FanReferenceResolver.FormatWmiModeName(wmiMode), wmiMode, variantBit, fanm);
        return true;
    }

    /// <summary>Resolve the ROM slot from the ZPC loader inputs, not the WMI performance mode.</summary>
    public static int GetFactorySlot(byte fanm, int variantBit)
    {
        ArgumentOutOfRangeException.ThrowIfGreaterThan(fanm, (byte)4);
        ArgumentOutOfRangeException.ThrowIfNegative(variantBit);
        ArgumentOutOfRangeException.ThrowIfGreaterThan(variantBit, 1);
        return fanm + variantBit * 5;
    }

    public static ZpcFanTable GetFactoryTable(byte fanm, int variantBit)
    {
        int slot = GetFactorySlot(fanm, variantBit);
        return DecodeTable(Convert.FromHexString(DistinctTables[SlotToDistinctTable[slot]]));
    }

    /// <summary>Decode the packed records or a coherent 132-byte snapshot with zero padding.</summary>
    public static ZpcFanTable DecodeTable(ReadOnlySpan<byte> source)
    {
        if (source.Length != TableSizeBytes &&
            (source.Length != SnapshotSizeBytes || source[TableSizeBytes..].IndexOfAnyExcept((byte)0) >= 0))
            throw new ArgumentException("Expected 121 ZPC record bytes, optionally followed by 11 zero bytes.", nameof(source));

        var stages = new FactoryFanStage[StageCount];
        for (int index = 0; index < StageCount; index++)
        {
            var record = source.Slice(index * RecordSize, RecordSize);
            if (record[0] != index || record[2..6].IndexOfAnyInRange((byte)128, byte.MaxValue) >= 0 ||
                record[10] > 1)
                throw new ArgumentException($"Invalid ZPC stage {index}.", nameof(source));

            stages[index] = new FactoryFanStage(index, record[1], record[2], record[3], record[4], record[5],
                BinaryPrimitives.ReadUInt16BigEndian(record[6..8]), BinaryPrimitives.ReadUInt16BigEndian(record[8..10]),
                record[10], Convert.ToHexStringLower(record));
        }
        return new ZpcFanTable(Array.AsReadOnly(stages));
    }

    private static readonly int[] SlotToDistinctTable = [0, 1, 2, 3, 3, 0, 4, 2, 3, 3];

    // Table bytes extracted from capsule offset 0x1F7F78 (EC image offset 0x10148).
    private static readonly string[] DistinctTables =
    [
        "00ff37003700000000000101053c263c26083408340102054136413609c409c40103ff463b463b0c1c0c1c0004ff4b404b400f0a0f0a0005ff50454e45132413240006ff7f4a524a157c157c0007ff7f7f7f4d177017d40008ff7f7f7f7f177017d40009ff7f7f7f7f177017d4000aff7f7f7f7f177017d400",
        "00ff2e0037000000000001010533263a26079e079e010205382d3d36083408340103053b32403908fc08fc0104053e37433c09c409c4010505423a463f0af00af00106ff463d4b420c1c0c1c0007ff4b414e450d7a0d7a0008ff7f457f4a0f0a0f0a0009ff7f7f7f7f0f0a0f0a000aff7f7f7f7f177017d400",
        "00ff2d0035000000000001010534263a26070807080102053f2c3f34079e079e0103054433443908340834010405483e483e08fc08fc0105054b434c4309c409c4010605504756470af00af00007057f4a7f4b0c1c0c1c0008ff7f7f7f7f0c1c0c1c0009ff7f7f7f7f0c1c0c1c000aff7f7f7f7f177017d400",
        "00ff3c0037000000000001010541263c2607080708010205463b4136079e079e0103054b40463b083408340104057f454a3f08fc08fc0105057f7f504409c409c40106057f7f7f490af00af00007ff7f7f7f7f0af00af00008ff7f7f7f7f0af00af00009ff7f7f7f7f0af00af0000aff7f7f7f7f177017d400",
        "00ff2e0037000000000001010533263a26079e079e010205382d3d36083408340103053b32403908fc08fc0104053e37433c09c409c4010505423a463f0af00af00106ff463d4b420c1c0c1c0007ff4b414e450d7a0d7a0008ff7f45554a0f0a0f0a0009ff7f7f7f4d10fe10fe000aff7f7f7f7f177017d400",
    ];
}

public sealed class ZpcFanTable
{
    internal ZpcFanTable(IReadOnlyList<FactoryFanStage> stages) => Stages = stages;

    public IReadOnlyList<FactoryFanStage> Stages { get; }
    public int CpuCustomCeilingRpm => Stages[^1].CpuTargetRpm;
    public int GpuCustomCeilingRpm => Stages[^1].GpuTargetRpm;

    /// <summary>Rising factory projection for one sensor, with the other sensor held below its threshold.</summary>
    public (int[] Temperatures, int[] Targets, int LeadIn) GetRisingCurve(bool gpu)
    {
        var temperatures = new List<int>();
        var targets = new List<int>();
        for (int index = 0; index < Stages.Count - 1; index++)
        {
            var stage = Stages[index];
            int threshold = gpu ? stage.GpuRiseC : stage.CpuRiseC;
            if (threshold >= FactoryFanReference.DisabledTransitionCelsius)
                break;
            temperatures.Add(threshold);
            targets.Add(gpu ? Stages[index + 1].GpuTargetRpm : Stages[index + 1].CpuTargetRpm);
        }
        return (temperatures.ToArray(), targets.ToArray(), gpu ? Stages[0].GpuTargetRpm : Stages[0].CpuTargetRpm);
    }

    public FactoryFanTable ToFactoryFanTable(string modeName, byte wmiMode, int variantBit, byte fanm)
    {
        int slot = ZpcFanReference.GetFactorySlot(fanm, variantBit);
        return new FactoryFanTable(modeName, wmiMode, variantBit, fanm,
            0x10148 + slot * ZpcFanReference.TableSizeBytes, Stages, NativeFanTableLayout.Emira);
    }
}
