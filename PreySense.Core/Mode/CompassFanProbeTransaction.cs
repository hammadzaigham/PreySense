namespace PreySense.Mode;

/// <summary>Runs the bounded Performance CPU probe against an exclusive diagnostic transport.</summary>
internal static class CompassFanProbeTransaction
{
    internal sealed record Snapshot(byte Mode, int CpuStage, byte[] Table);
    internal sealed record Result(bool WriteVerified, bool SamplingCompleted, bool Restored, string Detail);

    internal static Result Run(Func<Snapshot?> readCoherent, Func<ushort, byte, byte[], bool> writeByte,
        Func<bool> sampleWhileSafe)
    {
        Snapshot? initial = readCoherent();
        if (initial is null || !CompassFanReference.TryPlanPerformanceCpuProbe(
                initial.Table, initial.Mode, initial.CpuStage, out ushort address, out byte original, out byte proposed))
            return new(false, false, false, "A coherent factory baseline in Performance CPU stage 5 is required.");

        byte[] baseline = initial.Table.ToArray();
        byte[] expected = baseline.ToArray();
        expected[address - 0x0800] = proposed;
        bool Matches(Snapshot? current, byte[] table) =>
            current is not null && current.Mode == initial.Mode && current.Table.AsSpan().SequenceEqual(table);

        Snapshot? preflight = readCoherent();
        if (!Matches(preflight, baseline) || preflight!.CpuStage != initial.CpuStage)
            return new(false, false, false, "The mode, stage, or table changed before the write.");

        bool verified = false, sampled = false, restored = false;
        string detail;
        try
        {
            verified = writeByte(address, proposed, baseline) && Matches(readCoherent(), expected);
            sampled = verified && sampleWhileSafe() && Matches(readCoherent(), expected);
            detail = sampled ? "Write verified and sampling completed."
                : verified ? "Sampling aborted." : "Write did not verify.";
        }
        catch (Exception ex)
        {
            detail = $"Probe interrupted: {ex.Message}";
        }
        finally
        {
            try
            {
                Snapshot? current = readCoherent();
                if (Matches(current, baseline))
                    restored = true;
                else if (Matches(current, expected))
                {
                    writeByte(address, original, expected);
                    restored = Matches(readCoherent(), baseline);
                }
            }
            catch (Exception)
            {
                // A failed read or write cannot establish restoration.
                restored = false;
            }
        }

        return new(verified, sampled, restored, restored ? detail : detail + " Exact restoration could not be verified.");
    }
}
