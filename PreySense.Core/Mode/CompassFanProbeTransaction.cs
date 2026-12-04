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

    internal static Result RunResponseProbe(Func<Snapshot?> readCoherent, Func<ushort, byte, byte[], bool?> writeByte,
        Func<byte[], bool> sampleWhileSafe)
    {
        var initial = readCoherent();
        if (initial is null || !CompassFanReference.TryPlanResponseProbe(initial.Table, initial.Mode, initial.CpuStage))
            return new(false, false, false, "A coherent factory baseline in Performance CPU stage 9 is required.");

        byte[] baseline = initial.Table.ToArray();
        var (intermediate, modified) = ResponseTables(baseline);
        const ushort address = CompassFanReference.ResponseProbeAddress;
        const int offset = address - 0x0800;
        bool attempted = true, verified = false, sampled = false, restored = false;
        string detail;
        try
        {
            if (writeByte(address, intermediate[offset], baseline) is null)
            {
                attempted = false;
                return new(false, false, false, "Final preflight blocked the write.");
            }
            if (MatchesTable(readCoherent(), initial.Mode, intermediate, requireResponseStage: true))
            {
                if (writeByte(address + 1, modified[offset + 1], intermediate) is not null)
                    verified = MatchesTable(readCoherent(), initial.Mode, modified, requireResponseStage: true);
            }
            sampled = verified && sampleWhileSafe(modified) &&
                MatchesTable(readCoherent(), initial.Mode, modified, requireResponseStage: true);
            detail = sampled ? "Both target bytes verified throughout sampling."
                : verified ? "Target readback verified; sampling aborted."
                : "The complete target word did not verify.";
        }
        catch (Exception ex)
        {
            detail = $"Probe interrupted: {ex.Message}";
        }
        finally
        {
            try
            {
                restored = attempted && RestoreResponseProbe(readCoherent, writeByte, baseline, initial.Mode);
            }
            catch (Exception) { restored = false; }
        }
        return new(verified, sampled, restored, restored ? detail : detail + " Exact restoration could not be verified.");
    }

    internal static bool RestoreResponseProbe(Func<Snapshot?> readCoherent, Func<ushort, byte, byte[], bool?> writeByte,
        byte[] baseline, byte mode)
    {
        const ushort address = CompassFanReference.ResponseProbeAddress;
        const int offset = address - 0x0800;
        var (intermediate, modified) = ResponseTables(baseline);
        var current = readCoherent();
        if (MatchesTable(current, mode, baseline)) return true;
        if (MatchesTable(current, mode, modified))
        {
            writeByte(address + 1, baseline[offset + 1], modified);
            current = readCoherent();
        }
        if (!MatchesTable(current, mode, intermediate)) return MatchesTable(current, mode, baseline);
        writeByte(address, baseline[offset], intermediate);
        return MatchesTable(readCoherent(), mode, baseline);
    }

    internal static (byte[] Intermediate, byte[] Modified) ResponseTables(byte[] baseline)
    {
        const int offset = CompassFanReference.ResponseProbeAddress - 0x0800;
        var intermediate = baseline.ToArray();
        intermediate[offset] = CompassFanReference.ResponseProbeTargetRpm >> 8;
        var modified = intermediate.ToArray();
        modified[offset + 1] = CompassFanReference.ResponseProbeTargetRpm & 0xFF;
        return (intermediate, modified);
    }

    private static bool MatchesTable(Snapshot? current, byte mode, byte[] table, bool requireResponseStage = false) =>
        current is not null && current.Mode == mode && current.Table.AsSpan().SequenceEqual(table) &&
        (!requireResponseStage || current.CpuStage == CompassFanReference.ResponseProbeStage);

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
