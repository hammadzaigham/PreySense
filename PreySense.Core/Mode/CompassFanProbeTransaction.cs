namespace PreySense.Mode;

/// <summary>Runs the bounded Performance CPU probe against an exclusive diagnostic transport.</summary>
internal static class CompassFanProbeTransaction
{
    internal sealed record Snapshot(byte Mode, int CpuStage, byte[] Table);
    internal sealed record Result(bool WriteVerified, bool SamplingCompleted, bool Restored, string Detail,
        bool WriteAccepted = false);

    internal static Result Run(Func<Snapshot?> readCoherent, Func<ushort, byte, byte[], bool?> writeByte,
        Func<byte[], bool> sampleWhileSafe)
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

        bool writeAccepted = false, verified = false, sampled = false, restored = false;
        bool restorationNeeded = true;
        string detail;
        try
        {
            // Null indicates that fresh preconditions blocked the hardware call.
            bool? transportReportedSuccess = writeByte(address, proposed, baseline);
            if (transportReportedSuccess is null)
            {
                restorationNeeded = false;
                return new(false, false, false, "Final preflight blocked the write.", false);
            }
            writeAccepted = transportReportedSuccess == true;
            verified = Matches(readCoherent(), expected);
            sampled = verified && sampleWhileSafe(expected) && Matches(readCoherent(), expected);
            detail = sampled ? "Write verified and sampling completed."
                : verified ? "Sampling aborted." : "Write did not verify.";
            if (transportReportedSuccess == false && verified)
                detail += " The transport reported failure despite matching readback.";
        }
        catch (Exception ex)
        {
            detail = $"Probe interrupted: {ex.Message}";
        }
        finally
        {
            try
            {
                restored = restorationNeeded &&
                    Restore(readCoherent, writeByte, baseline, initial.Mode, address, original, proposed);
            }
            catch (Exception)
            {
                // A failed read or write cannot establish restoration.
                restored = false;
            }
        }

        return new(verified, sampled, restored, restored ? detail : detail + " Exact restoration could not be verified.", writeAccepted);
    }

    internal static bool Restore(Func<Snapshot?> readCoherent, Func<ushort, byte, byte[], bool?> writeByte,
        byte[] baseline, byte mode, ushort address, byte original, byte proposed)
    {
        Snapshot? current = readCoherent();
        if (current is null || current.Mode != mode) return false;
        if (current.Table.AsSpan().SequenceEqual(baseline)) return true;
        byte[] expected = baseline.ToArray();
        expected[address - 0x0800] = proposed;
        if (!current.Table.AsSpan().SequenceEqual(expected)) return false;
        writeByte(address, original, expected);
        return readCoherent() is { } restored && restored.Mode == mode &&
            restored.Table.AsSpan().SequenceEqual(baseline);
    }
}
