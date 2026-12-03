using System.Buffers.Binary;

namespace PreySense.Mode;

/// <summary>Compiles ZGRJ records for offline validation. Encoding validity does not authorize hardware writes.</summary>
internal static class CompassFanTableCompiler
{
    internal const int SnapshotSizeBytes = 132;

    internal static byte[] Compile(IReadOnlyList<CompassFanStage> stages)
    {
        if (stages.Count != CompassFanReference.StageCount)
            throw new ArgumentException("Expected eleven ZGRJ stages.", nameof(stages));

        var table = new byte[CompassFanReference.TableSizeBytes];
        for (int index = 0; index < stages.Count; index++)
        {
            CompassFanStage stage = stages[index];
            if (stage.Index != index || stage.TransitionCounter is < 0 or > byte.MaxValue ||
                !AreThresholdsEncodable(stage) ||
                stage.CpuTargetRpm is < 0 or > ushort.MaxValue || stage.GpuTargetRpm is < 0 or > ushort.MaxValue)
                throw new ArgumentException($"Invalid ZGRJ stage {index}.", nameof(stages));

            Span<byte> record = table.AsSpan(index * CompassFanReference.RecordSize, CompassFanReference.RecordSize);
            record[0] = (byte)stage.Index;
            record[1] = (byte)stage.TransitionCounter;
            record[2] = (byte)stage.CpuRise;
            record[3] = (byte)stage.CpuFall;
            record[4] = (byte)stage.GpuRise;
            record[5] = (byte)stage.GpuFall;
            BinaryPrimitives.WriteUInt16BigEndian(record[6..8], (ushort)stage.CpuTargetRpm);
            BinaryPrimitives.WriteUInt16BigEndian(record[8..10], (ushort)stage.GpuTargetRpm);
        }
        return table;
    }

    internal static bool MatchesFactorySnapshot(ReadOnlySpan<byte> snapshot, byte mode)
    {
        if (snapshot.Length != SnapshotSizeBytes ||
            snapshot[CompassFanReference.TableSizeBytes..].IndexOfAnyExcept((byte)0) >= 0)
            return false;

        var factory = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(mode)];
        return snapshot[..CompassFanReference.TableSizeBytes].SequenceEqual(Compile(factory));
    }

    private static bool AreThresholdsEncodable(CompassFanStage stage) =>
        stage.CpuRise is >= 0 and <= 127 && stage.CpuFall is >= 0 and <= 127 &&
        stage.GpuRise is >= 0 and <= 127 && stage.GpuFall is >= 0 and <= 127;
}
