using System.Buffers.Binary;
using System.Collections.ObjectModel;

namespace PreySense.Mode;

/// <summary>
/// Display-only reference from the hash-verified ZGRJ EC 1.05 image in the Acer V1.20 capsule.
/// Mode mapping is based on coherent issue #91 captures. These records are display-only.
/// </summary>
public static class CompassFanReference
{
    public const string EcSha256 = "266dca8621ac14f85efab40c01d38165237ae10f641f19df802d1510f9812c95";
    public const int RecordSize = 10;
    public const int StageCount = 11;
    public const int TableSizeBytes = RecordSize * StageCount;
    internal const int ResponseProbeStage = 9;
    internal const ushort ResponseProbeAddress = 0x0860;
    internal const int ResponseProbeTargetRpm = 4350;
    public const int SnapshotSizeBytes = 132;
    public const ushort TableBaseAddress = 0x0800;
    public const ushort FanmAddress = 0x0554;
    public const ushort CpuStageAddress = 0x0555;
    public const ushort ExpectedChipId = 0x5570;

    // Broadest defensible bounds from verified ZGRJ factory tables (Turbo 6050/6100) and
    // measured OEM Max peaks (6436 CPU / 6039 GPU).
    public const int MinFactoryCpuRpm = 0;
    public const int MinNonZeroFactoryCpuRpm = 1750;
    public const int MinFactoryGpuRpm = 1750;
    public const int MaxDefensibleCpuRpm = 6436;
    public const int MaxDefensibleGpuRpm = 6100;

    public static IReadOnlyList<IReadOnlyList<CompassFanStage>> Tables { get; } = LoadTables();

    // Quiet and Eco match both duplicate slots. The selected slot supplies the curve,
    // independent of which selector value the firmware uses at runtime.
    public static int FactorySlotForMode(byte mode) => mode switch
    {
        0x00 => 1,
        0x01 => 0,
        0x04 => 2,
        0x05 => 3,
        0x06 => 4,
        _ => throw new ArgumentOutOfRangeException(nameof(mode))
    };

    public static bool TryFanmSlotForMode(byte mode, out byte fanmSlot)
    {
        switch (mode)
        {
            case 0x00: fanmSlot = 1; return true;
            case 0x01: fanmSlot = 0; return true;
            case 0x04: fanmSlot = 2; return true;
            case 0x05: fanmSlot = 3; return true;
            case 0x06: fanmSlot = 4; return true;
            default: fanmSlot = 0; return false;
        }
    }

    public static bool TryModeFromFanmSlot(byte fanmSlot, out byte mode)
    {
        switch (fanmSlot)
        {
            case 0: mode = 0x01; return true;
            case 1: mode = 0x00; return true;
            case 2: mode = 0x04; return true;
            case 3: mode = 0x05; return true;
            case 4: mode = 0x06; return true;
            default: mode = 0; return false;
        }
    }

    public static (int[] Temperatures, int[] Targets, int LeadIn) GetRisingCurveForMode(byte mode, bool gpu) =>
        GetRisingCurve(FactorySlotForMode(mode), gpu);

    // An offline plan only. Keep the high byte fixed so a staged two-byte update is unnecessary.
    internal static bool TryPlanPerformanceCpuProbe(ReadOnlySpan<byte> baseline, byte mode,
        int cpuStage, out ushort address, out byte original, out byte proposed)
    {
        address = 0;
        original = proposed = 0;
        const int stage = 5;
        const int lowByteOffset = stage * RecordSize + 7;
        if (mode != 0x04 || cpuStage != stage || !CompassFanTableCompiler.MatchesFactorySnapshot(baseline, mode))
            return false;

        address = 0x0800 + lowByteOffset;
        original = baseline[lowByteOffset];
        proposed = 0xC4; // 2450 (0x0992) to 2500 (0x09C4) RPM.
        return true;
    }

    internal static bool TryPlanResponseProbe(ReadOnlySpan<byte> baseline, byte mode, int cpuStage)
    {
        if (mode != 0x04 || cpuStage != ResponseProbeStage ||
            !CompassFanTableCompiler.MatchesFactorySnapshot(baseline, mode))
            return false;

        var stages = Tables[FactorySlotForMode(mode)];
        int original = stages[ResponseProbeStage].CpuTargetRpm;
        int intermediate = (ResponseProbeTargetRpm & 0xFF00) | (original & 0xFF);
        return original == 3800 && ResponseProbeTargetRpm - original is >= 500 and <= 1000 &&
            original > stages[ResponseProbeStage - 1].CpuTargetRpm &&
            intermediate >= original && intermediate <= ResponseProbeTargetRpm &&
            ResponseProbeTargetRpm < stages[ResponseProbeStage + 1].CpuTargetRpm;
    }

    /// <summary>
    /// Qualifies the verified PHN16-71 ZGRJ EC firmware family without gating on an exact BIOS version.
    /// Rejects unrelated models (e.g., PHN16S-71, PHN16-71S) and unverified EC versions.
    /// </summary>
    public static bool Matches(FanReferenceIdentity? identity) =>
        identity?.Model?.Trim() is { } model &&
        (model.Equals("Predator PHN16-71", StringComparison.OrdinalIgnoreCase) ||
         model.Equals("PHN16-71", StringComparison.OrdinalIgnoreCase)) &&
        identity.EcVersion?.Trim() is { } ec &&
        (ec.Equals("1.05", StringComparison.OrdinalIgnoreCase) ||
         ec.Equals("1.5", StringComparison.OrdinalIgnoreCase));

    public static bool TryDecodeTable(ReadOnlySpan<byte> source, out IReadOnlyList<CompassFanStage> stages, out string? error)
    {
        stages = Array.Empty<CompassFanStage>();
        if (source.Length != TableSizeBytes)
        {
            error = $"Expected {TableSizeBytes} bytes for eleven 10-byte ZGRJ stages, got {source.Length}.";
            return false;
        }

        var decoded = new CompassFanStage[StageCount];
        for (int index = 0; index < decoded.Length; index++)
        {
            var row = source.Slice(index * RecordSize, RecordSize);
            if (row[0] != index || row[2] > 127 || row[3] > 127 || row[4] > 127 || row[5] > 127)
            {
                error = $"Invalid ZGRJ stage {index}.";
                return false;
            }

            decoded[index] = new(row[0], row[1], row[2], row[3], row[4], row[5],
                BinaryPrimitives.ReadUInt16BigEndian(row[6..8]), BinaryPrimitives.ReadUInt16BigEndian(row[8..10]));
        }

        stages = Array.AsReadOnly(decoded);
        error = null;
        return true;
    }

    public static bool TryDecodeSnapshot(ReadOnlySpan<byte> snapshot132, out IReadOnlyList<CompassFanStage> stages, out string? error)
    {
        stages = Array.Empty<CompassFanStage>();
        if (snapshot132.Length != SnapshotSizeBytes)
        {
            error = $"Expected {SnapshotSizeBytes}-byte ZGRJ snapshot, got {snapshot132.Length}.";
            return false;
        }
        return TryDecodeTable(snapshot132[..TableSizeBytes], out stages, out error);
    }

    public static IReadOnlyList<CompassFanStage> DecodeTable(ReadOnlySpan<byte> source)
    {
        if (!TryDecodeTable(source, out var stages, out string? error))
            throw new ArgumentException(error, nameof(source));
        return stages;
    }

    /// <summary>Rising projection with the other sensor held below its transition threshold.</summary>
    public static (int[] Temperatures, int[] Targets, int LeadIn) GetRisingCurve(int fanm, bool gpu)
    {
        var stages = Tables[fanm];
        var temperatures = new List<int>(stages.Count - 1);
        var targets = new List<int>(stages.Count - 1);
        for (int index = 0; index < stages.Count - 1; index++)
        {
            int threshold = gpu ? stages[index].GpuRise : stages[index].CpuRise;
            // 127 is outside the measured operating range. Leave that transition off the chart.
            if (threshold >= 127)
                break;
            int target = gpu ? stages[index + 1].GpuTargetRpm : stages[index + 1].CpuTargetRpm;
            temperatures.Add(threshold);
            targets.Add(target);
        }
        return (temperatures.ToArray(), targets.ToArray(), gpu ? stages[0].GpuTargetRpm : stages[0].CpuTargetRpm);
    }

    private static ReadOnlyCollection<IReadOnlyList<CompassFanStage>> LoadTables()
    {
        string[] tables =
        [
            "00ff0f003a00000006d6010a37013d3506d606d6020a3c324038076c076c030a4037433b07d00802040a443b463e08ca08ca050a483f494109f609f606057f434c440a8c0abe07057f7f4f470bea0bea08ff7f7f7f4a0d160d4809ff7f7f7f7f0d160d480aff7f7f7f7f0d160d48",
            "00ff0f004000000006d6010a3701443b06d606d6020a3c32483f076c076c030a7f374b4307d00802040a7f7f4e4608ca08ca050a7f7f7f4909f609f606ff7f7f7f7f09f609f607ff7f7f7f7f09f609f608ff7f7f7f7f09f609f609ff7f7f7f7f09f609f60aff7f7f7f7f09f609f6",
            "00ff0f003700000006d6010a2f013a3206d606d6020a332b3d35076c076c030a362f403807d00802040a3933433b08ca08ca050a3c36463e099209c406053f3949410a8c0a8c0705423c4c440bea0bea08ff453f4f470d160d4809ff7f42524a0ed80ed80aff7f7f7f4d11621194",
            "00ff0f003400000006d6010a2e01392f06d606d6020a342b3e3407d00802030a3a2e433909f609f6040a3f34483e0bea0bea050a433a4d430ed80ed80605473f7f4a1162119407057f437f7f17a217d408ff7f7f7f7f17a217d409ff7f7f7f7f17a217d40aff7f7f7f7f17a217d4",
            "00ff0f004000000006d6010a3701443b06d606d6020a3c32483f076c076c030a7f374b4307d00802040a7f7f4e4608ca08ca050a7f7f7f4909f609f606ff7f7f7f7f09f609f607ff7f7f7f7f09f609f608ff7f7f7f7f09f609f609ff7f7f7f7f09f609f60aff7f7f7f7f09f609f6",
        ];
        return Array.AsReadOnly(tables.Select(table => DecodeTable(Convert.FromHexString(table))).ToArray());
    }
}

public sealed record CompassFanStage(int Index, int TransitionCounter, int CpuRise, int CpuFall,
    int GpuRise, int GpuFall, int CpuTargetRpm, int GpuTargetRpm);
