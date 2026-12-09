using System.Buffers.Binary;

namespace PreySense.Mode;

/// <summary>Native fan records decoded from Discovery_RTX ZGRB-E EC 1.06.</summary>
public static class DiscoveryFanReference
{
    public const string EcSha256 = "44307d9ddeb65198487c3bb931a6986d9107d3589f4518b277d55d961df03961";
    public const int RecordSize = 10;
    public const int StageCount = 12;
    public const int TableSizeBytes = RecordSize * StageCount;
    public const int SnapshotSizeBytes = 132;
    public const ushort TableBaseAddress = 0x0800;
    public const ushort VariantSelectorAddress = 0x054E;
    public const byte VariantSelectorMask = 0x03;
    public const ushort FanmAddress = 0x0554;
    public const ushort LoadedSlotAddress = 0x016F;
    public const ushort StageAddress = 0x0555;
    public const int MaxCpuRpm = 5900;
    public const int MaxGpuRpm = 6100;
    public const ushort ExpectedChipId = 0x5570;

    public static int DecodeCoolingGroup(byte selector) => selector & VariantSelectorMask;

    private static bool IsExactModel(string? value, string modelId) =>
        value?.Trim() is { } model &&
        (model.Equals($"Predator {modelId}", StringComparison.OrdinalIgnoreCase) ||
         model.Equals(modelId, StringComparison.OrdinalIgnoreCase));

    public static bool IsModel(string? value) =>
        IsExactModel(value, "PH16-71") || IsExactModel(value, "PH18-71");

    // #134: EQS_RTX uses the same ZGRB-E EC image and a byte-identical live factory slot.
    // Require the corresponding board for each model; do not infer compatibility from EC version alone.
    public static bool Matches(FanReferenceIdentity? identity) =>
        identity is not null && (identity.EcVersion?.Trim() is "1.06" or "1.6") &&
        ((IsExactModel(identity.Model, "PH16-71") &&
          string.Equals(identity.BoardProduct?.Trim(), "Discovery_RTX", StringComparison.OrdinalIgnoreCase)) ||
         (IsExactModel(identity.Model, "PH18-71") &&
          string.Equals(identity.BoardProduct?.Trim(), "EQS_RTX", StringComparison.OrdinalIgnoreCase)));

    // The ROM loader uses FANM plus a five-slot group offset. Mode names are
    // qualified against the actual WMI mode, FANM, loaded slot and full factory bytes.
    public static int SlotForMode(byte mode) => mode switch
    {
        1 => 0, 0 => 1, 4 => 2, 5 => 3, 6 => 4, _ => -1
    };

    public static FactoryFanTable? GetFactoryTable(byte mode, int group)
    {
        int fanm = SlotForMode(mode);
        if (fanm < 0 || group is < 0 or > 3) return null;
        int slot = group * 5 + fanm;
        byte[] raw = GetRawSlot(slot);
        var stages = new FactoryFanStage[StageCount];
        for (int i = 0; i < StageCount; i++)
        {
            var row = raw.AsSpan(i * RecordSize, RecordSize);
            stages[i] = new(i, row[1], row[2], row[3], row[4], row[5],
                BinaryPrimitives.ReadUInt16BigEndian(row[6..8]),
                BinaryPrimitives.ReadUInt16BigEndian(row[8..10]), 0,
                Convert.ToHexStringLower(row));
        }
        return new(FanReferenceResolver.FormatWmiModeName(mode), mode, group, fanm,
            0x1017C + slot * TableSizeBytes, Array.AsReadOnly(stages), NativeFanTableLayout.Discovery);
    }

    public static byte[] GetRawSlot(int slot) =>
        Convert.FromHexString(RomTables[SlotToTable[slot]]);

    public static bool MatchesFactory(byte mode, byte fanm, byte loadedSlot, ReadOnlySpan<byte> snapshot)
    {
        if (loadedSlot >= 20 || SlotForMode(mode) != fanm || loadedSlot % 5 != fanm ||
            snapshot.Length != SnapshotSizeBytes) return false;
        return snapshot[..TableSizeBytes].SequenceEqual(GetRawSlot(loadedSlot));
    }

    public static bool MatchesFactory(byte mode, byte fanm, byte loadedSlot, byte variantSelector, ReadOnlySpan<byte> snapshot) =>
        DecodeCoolingGroup(variantSelector) == loadedSlot / 5 &&
        MatchesFactory(mode, fanm, loadedSlot, snapshot);

    public static bool TryCompile(IReadOnlyList<NativeEcStageConfig>? stages,
        out byte[] bytes, out string? error)
    {
        bytes = [];
        error = null;
        if (stages is null || stages.Count != StageCount)
        {
            error = $"Discovery firmware requires twelve ten-byte records (received {stages?.Count ?? 0}).";
            return false;
        }
        var result = new byte[TableSizeBytes];
        for (int i = 0; i < StageCount; i++)
        {
            var s = stages[i];
            if (s.CpuFallC > s.CpuRiseC || s.GpuFallC > s.GpuRiseC)
            {
                string channel = s.CpuFallC > s.CpuRiseC ? "CPU" : "GPU";
                error = $"Invalid Discovery fan stage {i}: {channel} fall temperature must not exceed its rise temperature.";
                return false;
            }
            if (s.TransitionCounter is < 1 or > 255 ||
                s.CpuRiseC is < 0 or > 127 || s.CpuFallC is < 0 or > 127 ||
                s.GpuRiseC is < 0 or > 127 || s.GpuFallC is < 0 or > 127 ||
                s.CpuTargetRpm is < 0 or > MaxCpuRpm || s.GpuTargetRpm is < 0 or > MaxGpuRpm ||
                (i == StageCount - 1 && (s.CpuRiseC != 127 || s.GpuRiseC != 127)))
            {
                error = $"Invalid Discovery fan stage {i}.";
                return false;
            }
            var row = result.AsSpan(i * RecordSize, RecordSize);
            row[0] = (byte)i;
            row[1] = (byte)s.TransitionCounter;
            row[2] = (byte)s.CpuRiseC;
            row[3] = (byte)s.CpuFallC;
            row[4] = (byte)s.GpuRiseC;
            row[5] = (byte)s.GpuFallC;
            BinaryPrimitives.WriteUInt16BigEndian(row[6..8], (ushort)s.CpuTargetRpm);
            BinaryPrimitives.WriteUInt16BigEndian(row[8..10], (ushort)s.GpuTargetRpm);
        }
        bytes = result;
        return true;
    }

    public static byte[] BuildSoftwareTargets(FactoryFanTable factory, int cpu, int gpu)
    {
        if (factory.Layout != NativeFanTableLayout.Discovery) throw new ArgumentException("Expected Discovery table.", nameof(factory));
        byte[] bytes = GetRawSlot(factory.VariantBit * 5 + factory.EcModeCode);
        for (int i = 0; i < StageCount; i++)
        {
            BinaryPrimitives.WriteUInt16BigEndian(bytes.AsSpan(i * RecordSize + 6, 2), (ushort)Math.Clamp(cpu, 0, MaxCpuRpm));
            BinaryPrimitives.WriteUInt16BigEndian(bytes.AsSpan(i * RecordSize + 8, 2), (ushort)Math.Clamp(gpu, 0, MaxGpuRpm));
        }
        return bytes;
    }

    public static bool IsValidCandidate(ReadOnlySpan<byte> bytes)
    {
        if (bytes.Length != TableSizeBytes) return false;
        for (int i = 0; i < StageCount; i++)
        {
            var row = bytes.Slice(i * RecordSize, RecordSize);
            if (row[0] != i || row[1] == 0 || row[2] > 127 || row[3] > row[2] ||
                row[4] > 127 || row[5] > row[4] ||
                BinaryPrimitives.ReadUInt16BigEndian(row[6..8]) > MaxCpuRpm ||
                BinaryPrimitives.ReadUInt16BigEndian(row[8..10]) > MaxGpuRpm ||
                (i == StageCount - 1 && (row[2] != 127 || row[4] != 127))) return false;
        }
        return true;
    }

    private static readonly int[] SlotToTable = [0,1,2,3,1,4,5,6,7,5,8,9,10,11,9,12,13,14,15,13];
    private static readonly string[] RomTables =
    [
        "00ff31003100000000000105362c362c06d606d602053b313b31076c076c030540364036080208020405453b453b0898089805ff4a404a4009c409c406ff4f454f450a5a0a8c07ff7f4a544a0b860b8608ff7f7f7f4f0ce40ce409ff7f7f7f7f0ce40ce40aff7f7f7f7f0ce40ce40bff7f7f7f7f0ce40ce4",
        "00ff3c003b000000000001054236413506d606d60205483c473b076c076c03057f424d410802080204057f7f53470898089805ff7f7f7f4d09c409c406ff7f7f7f7f09c409c407ff7f7f7f7f09c409c408ff7f7f7f7f09c409c409ff7f7f7f7f09c409c40aff7f7f7f7f09c409c40bff7f7f7f7f09c409c4",
        "00ff2d002c000000000001053128302706d606d60205352c342b076c076c03053930382f0802080204053d343c330898089805ff4138403709c409c406ff453c443b0a5a0a8c07ff4940483f0b860b8608ff4d444c430ce40ce409ff7f4850470e420e740aff7f7f534b10cc10cc0bff7f7f7f4e122a128e",
        "00ff32003300000000000105372d382e0802080202053c323d330898089803054137423809c409c40405463c473d0b860b8605ff4b414c420e420e7406ff50465147122a128e07ff7f4b7f4c170c17d408ff7f7f7f7f170c17d409ff7f7f7f7f170c17d40aff7f7f7f7f170c17d40bff7f7f7f7f170c17d4",
        "00ff370033000000000001053c32382e06d606d6020541373d33076c076c0305463c42380802080204054b41473d0898089805ff50464c4209c409c406ff554b51470a5a0a8c07ff7f50564c0b860b8608ff7f7f7f510ce40ce409ff7f7f7f7f0ce40ce40aff7f7f7f7f0ce40ce40bff7f7f7f7f0ce40ce4",
        "00ff41003d000000000001054939433706d606d602055141493d076c073a03057f494f430802080204057f7f55490898089805ff7f7f7f4f09c409c406ff7f7f7f7f09c409c407ff7f7f7f7f09c409c408ff7f7f7f7f09c409c409ff7f7f7f7f09c409c40aff7f7f7f7f09c409c40bff7f7f7f7f09c409c4",
        "00ff3400380000000000010538303b3506d606d602053c343e38076c076c03054038413b080208020405443c443e0898089805ff4840474109c409c406ff4c444a440a5a0a8c07ff50484d470b860b8608ff544c504a0ce40ce409ff7f50534d0e420e740aff7f7f565010cc10cc0bff7f7f7f53122a128e",
        "00ff3c0032000000000001054137382c080208020205463c3e320898089803054b41443809c409c4040550464a3e0b860b8605ff554b50440e420e7406ff5a50564a122a128e07ff7f557f50170c17d408ff7f7f7f7f170c17d409ff7f7f7f7f170c17d40aff7f7f7f7f170c17d40bff7f7f7f7f170c17d4",
        "00ff2f003000000000000105342a352b06d606d60205392f3a30079e076c03053e343f350802083404054339443a08ca08ca05ff483e493f09f609f606ff4d434e440a8c0a8c07ff7f4853490bb80bb808ff7f7f7f4e0d160ce409ff7f7f7f7f0d160ce40aff7f7f7f7f0d160ce40bff7f7f7f7f0d160ce4",
        "00ff38003b000000000001053e32413506d606d602054438473b079e076c03057f3e4d410802083404057f7f534708ca08ca05ff7f7f7f4d09f609f606ff7f7f7f7f09f609f607ff7f7f7f7f09f609f608ff7f7f7f7f09f609f609ff7f7f7f7f09f609f60aff7f7f7f7f09f609f60bff7f7f7f7f09f609f6",
        "00ff2b002c000000000001052f26302706d606d60205332a342b079e076c0305372e382f0802083404053b323c3308ca08ca05ff3f36403709f609f606ff433a443b0a8c0a8c07ff473e483f0bb80bb808ff4b424c430d160ce409ff7f4650470e740e740aff7f7f534b109a109a0bff7f7f7f4e12c012c0",
        "00ff32003700000000000105372d3c320802083402053c32413708ca08ca03054137463c09f609f60405463c4b410bb80bb805ff4b4150460e740e7406ff5046554b12c012c007ff7f4b7f50170c17d408ff7f7f7f7f170c17d409ff7f7f7f7f170c17d40aff7f7f7f7f170c17d40bff7f7f7f7f170c17d4",
        "00ff390030000000000001053e34352b06d606d6020543393a30079e076c0305483e3f350802083404054d43443a08ca08ca05ff5248493f09f609f606ff574d4e440a8c0a8c07ff7f5253490bb80bb808ff7f7f7f4e0d160ce409ff7f7f7f7f0d160ce40aff7f7f7f7f0d160ce40bff7f7f7f7f0d160ce4",
        "00ff3e00390000000000010548343f3306d606d60205523e4539079e076c03057f484b3f0802083404057f7f514508ca08ca05ff7f7f7f4b09f609f606ff7f7f7f7f09f609f607ff7f7f7f7f09f609f608ff7f7f7f7f09f609f609ff7f7f7f7f09f609f60aff7f7f7f7f09f609f60bff7f7f7f7f09f609f6",
        "00ff370032000000000001053b33352f06d606d602053f373832079e076c0305433b3b35080208340405473f3e3808ca08ca05ff4b43413b09f609f606ff4f47443e0a8c0a8c07ff534b47410bb80bb808ff574f4a440d160ce409ff7f534d470e740e740aff7f7f504a109a109a0bff7f7f7f4d12c012c0",
        "00ff3c00350000000000010541373a30080208340205463c3f3508ca08ca03054b41443a09f609f604055046493f0bb80bb805ff554b4e440e740e7406ff5a50534912c012c007ff7f557f4e170c17d408ff7f7f7f7f170c17d409ff7f7f7f7f170c17d40aff7f7f7f7f170c17d40bff7f7f7f7f170c17d4",
    ];
}
