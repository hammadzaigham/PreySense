using System.Diagnostics;
using System.Text.Json;
using PreySense.Core.Hardware;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Core.Diagnostics;

public sealed record CompassFanSamplingCompleteness(
    bool BaselineSamplingCompleted,
    bool ModifiedSamplingCompleted,
    bool RestoredSamplingCompleted);

public sealed record CompassFanStageConsistency(
    bool BaselineStageConsistent,
    bool ModifiedStageConsistent,
    bool RestoredStageConsistent,
    bool PostRestorationStageChanged);

public sealed record CompassFanDiagnosticVerdict(
    string WriteOutcome,
    bool WriteAccepted,
    bool ReadbackVerified,
    bool MutationPersisted,
    string RpmResponse,
    CompassFanSamplingCompleteness SamplingCompleteness,
    CompassFanStageConsistency StageConsistency,
    bool ExactRestoration);

public static class CompassFanValidation
{
    private const ushort Chip = 0x5570;
    private const byte Performance = 4;
    private const byte PerformanceSlot = 2;
    private const int CpuStage = CompassFanReference.ResponseProbeStage;

    private sealed record RecoveryJournal(FanReferenceIdentity Signature, byte Mode, ushort Chip,
        ushort Address, byte Original, byte Proposed, string Baseline, bool ResponseProbe = false);

    public static int Run(string reportPath, string? recoverFrom = null)
    {
        var samples = new List<object>();
        var writes = new List<object>();
        var snapshots = new List<object>();
        var failures = new List<string>();
        bool writeAttempted = false;
        var baselineRpms = new List<int>();
        var modifiedRpms = new List<int>();
        var restoredRpms = new List<int>();
        var timer = Stopwatch.StartNew();
        bool baselineSamplingCompleted = false;
        bool restoredSamplingCompleted = false;
        bool postRestorationStageChanged = false;
        bool writeAccepted = false;
        string journalPath = Path.ChangeExtension(reportPath, ".recovery.json");
        using var report = new StreamWriter(new FileStream(reportPath, FileMode.CreateNew, FileAccess.Write));
        var identity = new SystemHardwareDiagnosticsProbe();
        var signature = new FanReferenceIdentity(identity.ReadModel(), identity.ReadBiosVersion(), identity.ReadEcFirmwareVersion());
        CompassFanProbeTransaction.Result result;
        try
        {
            result = Execute();
        }
        catch (Exception ex)
        {
            result = new(false, false, false, $"Diagnostic could not complete: {ex.Message}");
        }
        bool mutationAttempted = recoverFrom is null && writeAttempted;
        string writeOutcome = recoverFrom is not null ? "recovery"
            : result.WriteVerified ? "readback-verified"
            : mutationAttempted ? "attempted-unverified" : "not-attempted";
        var baselineRpm = CompassFanRpmWindow.Summarize(baselineRpms);
        var modifiedRpm = CompassFanRpmWindow.Summarize(modifiedRpms);
        var restoredRpm = CompassFanRpmWindow.Summarize(restoredRpms);
        string rpmResponse = result.SamplingCompleted && restoredSamplingCompleted &&
            CompassFanRpmWindow.HasRepeatableRise(baselineRpm, modifiedRpm, restoredRpm)
                ? "rise-observed" : "inconclusive";
        var verdict = new CompassFanDiagnosticVerdict(
            writeOutcome, writeAccepted, result.WriteVerified, result.SamplingCompleted, rpmResponse,
            new(baselineSamplingCompleted, result.SamplingCompleted, restoredSamplingCompleted),
            new(baselineSamplingCompleted, result.SamplingCompleted, restoredSamplingCompleted,
                postRestorationStageChanged),
            result.Restored);
        report.WriteLine(JsonSerializer.Serialize(new
        {
            signature, writeOutcome, writeAttempted, writeAccepted, readbackVerified = verdict.ReadbackVerified,
            mutationPersisted = verdict.MutationPersisted, rpmResponse, exactRestoration = verdict.ExactRestoration,
            samplingCompleteness = verdict.SamplingCompleteness, stageConsistency = verdict.StageConsistency,
            baselineRpm, modifiedRpm, restoredRpm, restoredSamplingCompleted, verdict,
            result, samples, writes, snapshots, failures
        },
            new JsonSerializerOptions { WriteIndented = true }));
        report.Flush();
        if ((result.Restored || !writeAttempted) && File.Exists(journalPath))
            File.Delete(journalPath);
        return result.Restored && (recoverFrom is not null || result.WriteVerified && result.SamplingCompleted) ? 0 : 1;

        CompassFanProbeTransaction.Result Execute()
        {
            if (!CompassFanReference.Matches(signature))
                return new(false, false, false, "Requires Predator PHN16-71 with verified ZGRJ EC firmware (1.05).");
            if (OtherControllersRunning())
                return new(false, false, false, "Another fan-control application is running.");

            using var wmi = new WmiController();
            var backend = CpuDriverRuntime.Backend;
            if (backend is null)
                return new(false, false, false, CpuDriverRuntime.Status);

            bool Fail(string reason)
            {
                failures.Add(reason);
                return false;
            }

            bool ReadState(out byte stage)
            {
                stage = 0;
                if (!wmi.TryGetPowerProfileWmi(out byte mode) || mode != Performance)
                    return Fail($"Performance mode did not verify (read 0x{mode:X2}).");
                if (!backend.TryReadIteEcChipId(out ushort chip, out _, out _) || chip != Chip)
                    return Fail($"Expected ITE 0x{Chip:X4} (read 0x{chip:X4}).");
                if (!backend.TryReadIteEcXramByte(0x0554, out byte slot, out string detail))
                    return Fail(detail);
                if (slot != PerformanceSlot)
                    return Fail($"Expected Performance FANM slot {PerformanceSlot}, read {slot}.");
                return backend.TryReadIteEcXramByte(0x0555, out stage, out detail) || Fail(detail);
            }

            CompassFanProbeTransaction.Snapshot? ReadCoherent()
            {
                var first = new byte[132];
                var second = new byte[132];
                if (!ReadState(out byte stage)) return null;
                if (!backend.TryReadIteEcXramBytes(0x0800, first, out string detail) ||
                    !backend.TryReadIteEcXramBytes(0x0800, second, out detail))
                {
                    Fail(detail);
                    return null;
                }
                if (!ReadState(out byte after)) return null;
                if (after != stage || !first.AsSpan().SequenceEqual(second))
                {
                    Fail($"EC snapshot changed during read (CPU stage {stage} to {after}).");
                    return null;
                }
                snapshots.Add(new { mode = Performance, stage, table = Convert.ToHexString(first) });
                return new(Performance, stage, first);
            }

            bool Sample(string phase, List<int>? rpmSamples = null)
            {
                bool ac = wmi.TryGetPowerStatus(out bool onAc, out _) && onAc;
                EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, signature.Model, out var thermal);
                int wmiCpu = wmi.CpuTemp, wmiGpu = wmi.GpuTemp;
                int? cpu = SelectTemperature(wmiCpu, thermal.CpuTempC);
                int? gpu = SelectTemperature(wmiGpu, thermal.GpuTempC);
                int? cpuRpm = thermal.CpuRpm, gpuRpm = thermal.GpuRpm;
                samples.Add(new { phase, elapsedMs = timer.ElapsedMilliseconds, ac, cpu, gpu, wmiCpu, wmiGpu, thermal, cpuRpm, gpuRpm });
                if (!ac) return Fail($"{phase}: AC power did not verify.");
                if (cpu is null or >= 75 || gpu is null or >= 75)
                    return Fail($"{phase}: missing or out-of-range temperature.");
                if (cpuRpm is null or <= 0 or >= 10000 || gpuRpm is null or < 0 or >= 10000)
                    return Fail($"{phase}: missing or out-of-range tachometer reading.");
                rpmSamples?.Add(cpuRpm.Value);
                return true;
            }

            if (!wmi.BothFansReadBackAuto() || (recoverFrom is null && !Sample("baseline")))
                return new(false, false, false, "Both fans must be in OEM Auto on AC with valid, cool telemetry.");

            bool? Write(ushort address, byte value, byte[] expectedTable)
            {
                const ushort highAddress = CompassFanReference.ResponseProbeAddress;
                const byte highTarget = CompassFanReference.ResponseProbeTargetRpm >> 8;
                const byte lowTarget = CompassFanReference.ResponseProbeTargetRpm & 0xFF;
                bool startsResponseProbe = address == highAddress && value == highTarget;
                bool applying = startsResponseProbe || (address == highAddress + 1 && value == lowTarget);
                if (startsResponseProbe)
                {
                    // Keep exact recovery evidence even if the process exits before finally can run.
                    using var journal = new FileStream(journalPath, FileMode.CreateNew, FileAccess.Write);
                    JsonSerializer.Serialize(journal, new
                    {
                        signature, mode = Performance, chip = Chip, address,
                        original = expectedTable[address - 0x0800], proposed = value,
                        baseline = Convert.ToHexString(expectedTable), responseProbe = true
                    });
                    journal.Flush(flushToDisk: true);
                }
                string detail = "Probe write preconditions failed.";
                bool knownWrite = applying || (address == highAddress && value == 0x0E) ||
                    (address == highAddress + 1 && value == 0xD8) ||
                    (address == 0x0839 && value == 0x92);
                bool attempted = knownWrite &&
                    !OtherControllersRunning() && wmi.BothFansReadBackAuto() &&
                    (!applying || (Sample("prewrite") && wmi.BothFansReadBackAuto())) &&
                    ReadCoherent() is { } fresh && (!applying || fresh.CpuStage == CpuStage) &&
                    fresh.Table.AsSpan().SequenceEqual(expectedTable) && !OtherControllersRunning();
                bool success = false;
                if (attempted)
                {
                    writeAttempted = true;
                    success = backend.TryWriteIteEcXramBytes(address, [value], out detail, requiredChipId: Chip);
                    writeAccepted |= applying && success;
                }
                writes.Add(new { address, value, attempted, success, detail });
                return attempted ? success : null;
            }

            bool Observe(string phase, byte[] expectedTable, List<int> rpmSamples, TimeSpan duration)
            {
                var window = Stopwatch.StartNew();
                while (window.Elapsed < duration)
                {
                    if (OtherControllersRunning()) return Fail("Another fan-control application started during sampling.");
                    var current = ReadCoherent();
                    if (current is null || current.CpuStage != CpuStage ||
                        !current.Table.AsSpan().SequenceEqual(expectedTable))
                    {
                        if (phase == "restored" && current is not null && current.CpuStage != CpuStage)
                            postRestorationStageChanged = true;
                        return Fail($"{phase}: the expected mode, CPU stage, or table did not persist.");
                    }
                    if (!wmi.BothFansReadBackAuto()) return Fail("OEM Auto ownership changed while sampling.");
                    if (!Sample(phase, rpmSamples)) return false;
                    Thread.Sleep(250);
                }
                return true;
            }

            if (recoverFrom is null)
            {
                var factory = ReadCoherent();
                if (factory is null || !CompassFanReference.TryPlanResponseProbe(factory.Table, factory.Mode, factory.CpuStage))
                    return new(false, false, false, "Performance CPU stage 9 with the exact factory table is required.");
                baselineSamplingCompleted = Observe("baseline", factory.Table, baselineRpms, TimeSpan.FromSeconds(8));
                if (!baselineSamplingCompleted ||
                    CompassFanRpmWindow.Summarize(baselineRpms) is not { IsStable: true })
                    return new(false, false, false, "CPU tachometer did not stabilize in the baseline window.");

                var transaction = CompassFanProbeTransaction.RunResponseProbe(ReadCoherent, Write,
                    expected => Observe("modified", expected, modifiedRpms, TimeSpan.FromSeconds(15)));
                if (transaction.Restored)
                {
                    try { restoredSamplingCompleted = Observe("restored", factory.Table, restoredRpms, TimeSpan.FromSeconds(10)); }
                    catch (Exception ex) { Fail($"Restored sampling interrupted: {ex.Message}"); }
                }
                return transaction;
            }

            try
            {
                using var journalStream = File.OpenRead(recoverFrom);
                if (journalStream.Length > 4096)
                    return new(false, false, false, "Recovery journal exceeds the expected size.");
                var journal = JsonSerializer.Deserialize<RecoveryJournal>(journalStream,
                    new JsonSerializerOptions { PropertyNameCaseInsensitive = true });
                if (journal is null || journal.Signature != signature || journal.Mode != Performance || journal.Chip != Chip)
                    return new(false, false, false, "Recovery journal hardware identity or mode does not match.");
                byte[] baseline = Convert.FromHexString(journal.Baseline);
                bool restored;
                if (journal.ResponseProbe)
                {
                    if (!CompassFanReference.TryPlanResponseProbe(baseline, Performance, CpuStage) ||
                        journal.Address != CompassFanReference.ResponseProbeAddress || journal.Original != 0x0E ||
                        journal.Proposed != (CompassFanReference.ResponseProbeTargetRpm >> 8))
                        return new(false, false, false, "Recovery journal does not match the response probe.");
                    restored = CompassFanProbeTransaction.RestoreResponseProbe(ReadCoherent, Write, baseline, Performance);
                }
                else
                {
                    if (!CompassFanReference.TryPlanPerformanceCpuProbe(baseline, Performance, 5,
                            out ushort address, out byte original, out byte proposed) ||
                        journal.Address != address || journal.Original != original || journal.Proposed != proposed)
                        return new(false, false, false, "Recovery journal does not match the original validation probe.");
                    restored = CompassFanProbeTransaction.Restore(ReadCoherent, Write, baseline,
                        Performance, address, original, proposed);
                }
                return new(false, false, restored, restored ? "Factory table verified."
                    : "Current table did not qualify for recovery or exact restoration did not verify.");
            }
            catch (Exception ex) when (ex is IOException or JsonException or ArgumentException or FormatException)
            {
                return new(false, false, false, $"Could not read the recovery journal: {ex.Message}");
            }
        }
    }

    public static CompassFanDiagnosticVerdict EvaluateVerdict(
        bool isRecovery,
        bool writeAttempted,
        bool writeAccepted,
        bool readbackVerified,
        bool mutationPersisted,
        bool baselineSamplingCompleted,
        bool modifiedSamplingCompleted,
        bool restoredSamplingCompleted,
        bool baselineStageConsistent,
        bool modifiedStageConsistent,
        bool restoredStageConsistent,
        bool postRestorationStageChanged,
        bool exactRestoration,
        int? baselineRpm,
        IReadOnlyList<int> modifiedCpuRpms)
    {
        bool mutationAttempted = !isRecovery && writeAttempted;
        string writeOutcome = isRecovery ? "recovery"
            : readbackVerified ? "readback-verified"
            : mutationAttempted ? "attempted-unverified" : "not-attempted";

        // Evaluate physical RPM response strictly from the preceding valid baseline & modified windows
        // so a post-restoration stage shift cannot invalidate an observed RPM response.
        bool riseObserved = readbackVerified && mutationPersisted && modifiedSamplingCompleted &&
            baselineRpm is int baseRpm &&
            modifiedCpuRpms.Count >= 2 &&
            modifiedCpuRpms[^1] >= baseRpm + 50 &&
            modifiedCpuRpms[^2] >= baseRpm + 50;

        string rpmResponse = riseObserved ? "rise-observed" : "inconclusive";

        return new CompassFanDiagnosticVerdict(
            WriteOutcome: writeOutcome,
            WriteAccepted: writeAccepted,
            ReadbackVerified: readbackVerified,
            MutationPersisted: mutationPersisted,
            RpmResponse: rpmResponse,
            SamplingCompleteness: new CompassFanSamplingCompleteness(
                baselineSamplingCompleted,
                modifiedSamplingCompleted,
                restoredSamplingCompleted),
            StageConsistency: new CompassFanStageConsistency(
                baselineStageConsistent,
                modifiedStageConsistent,
                restoredStageConsistent,
                postRestorationStageChanged),
            ExactRestoration: exactRestoration);
    }

    internal static int? SelectTemperature(int wmi, int? ec)
    {
        int? validWmi = wmi is > 0 and <= 125 ? wmi : null;
        int? validEc = ec is > 0 and <= 125 ? ec : null;
        return validWmi.HasValue && validEc.HasValue ? Math.Max(validWmi.Value, validEc.Value) : validWmi ?? validEc;
    }

    internal static bool OtherControllersRunning()
    {
        var processes = Process.GetProcesses();
        try
        {
            return processes.Any(process => process.Id != Environment.ProcessId &&
                (process.ProcessName.StartsWith("PreySense", StringComparison.OrdinalIgnoreCase) ||
                 process.ProcessName.StartsWith("PredatorSense", StringComparison.OrdinalIgnoreCase) ||
                 process.ProcessName.StartsWith("NitroSense", StringComparison.OrdinalIgnoreCase)));
        }
        finally
        {
            foreach (var process in processes) process.Dispose();
        }
    }
}
