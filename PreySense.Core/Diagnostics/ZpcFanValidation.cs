using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text.Json;
using System.Threading;
using PreySense.Core.Hardware;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Core.Diagnostics;

/// <summary>
/// Executable, bounded, self-restoring native EC write validation workflow for
/// Predator PH16-73 (Emira_ARX, BIOS V1.53, ZPC EC 1.05, ITE 0x5570).
/// </summary>
public static class ZpcFanValidation
{
    public const string ValidateFlag = "--validate-zpc-fan-write";
    public const string RecoverFlag = "--recover-zpc-fan-write";
    public const string ConfirmFlag = "--confirm-experimental-write";
    public const ushort ExpectedChipId = 0x5570;

    private const string SingleInstanceMutexName = "PreySenseApp_Unique_System_Mutex_999";
    private const int MaxJournalBytes = 4096;
    private static readonly TimeSpan SampleDuration = TimeSpan.FromSeconds(4);
    private static readonly TimeSpan SampleInterval = TimeSpan.FromMilliseconds(250);
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        WriteIndented = true,
        PropertyNameCaseInsensitive = true
    };

    public sealed record RecoveryJournal(
        FanReferenceIdentity Signature,
        byte WmiMode,
        byte Fanm,
        int VariantBit,
        int StageIndex,
        ushort ChipId,
        ushort Address,
        byte OriginalByte,
        byte ProposedByte,
        string BaselineHex,
        string CreatedUtc);

    /// <summary>
    /// Handles PH16-73 experimental validation CLI flags. Returns <see langword="false"/> if the arguments
    /// are unrelated so the host application can continue normal startup.
    /// </summary>
    public static bool TryHandleCliArgs(string[]? args, out int exitCode, string? baseDirectory = null)
    {
        exitCode = 0;
        if (args is null || args.Length == 0)
            return false;

        bool isValidate = args[0].Equals(ValidateFlag, StringComparison.OrdinalIgnoreCase);
        bool isRecover = args[0].Equals(RecoverFlag, StringComparison.OrdinalIgnoreCase);
        if (!isValidate && !isRecover)
            return false;

        if (args.Length < 2 || !args[1].Equals(ConfirmFlag, StringComparison.OrdinalIgnoreCase))
        {
            exitCode = 2;
            return true;
        }

        string rootDir = string.IsNullOrWhiteSpace(baseDirectory) ? AppContext.BaseDirectory : baseDirectory;
        string reportPath = Path.Combine(rootDir, $"zpc-fan-{Guid.NewGuid():N}.json");

        using var mutex = new Mutex(initiallyOwned: true, SingleInstanceMutexName, out bool ownsMutex);
        if (!ownsMutex)
        {
            exitCode = 3;
            return true;
        }

        try
        {
            if (isValidate)
            {
                if (args.Length != 2)
                {
                    exitCode = 2;
                    return true;
                }

                exitCode = Run(reportPath);
                return true;
            }

            string? journalPath = args.Length >= 3 ? args[2] : FindLatestPendingJournal(rootDir);
            if (string.IsNullOrWhiteSpace(journalPath))
            {
                exitCode = 2;
                return true;
            }

            exitCode = RecoverPendingJournal(journalPath, reportPath);
            return true;
        }
        finally
        {
            CpuDriverRuntime.Dispose();
            mutex.ReleaseMutex();
        }
    }

    /// <summary>Executes the bounded PH16-73 Turbo single-byte EC write validation and emits a sanitized JSON report.</summary>
    public static int Run(string reportPath)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(reportPath);
        return ExecuteCore(reportPath, recoverFromJournalPath: null);
    }

    /// <summary>Recovers an interrupted PH16-73 validation run from its persisted recovery journal.</summary>
    public static int RecoverPendingJournal(string journalPath, string reportPath)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(journalPath);
        ArgumentException.ThrowIfNullOrWhiteSpace(reportPath);
        return ExecuteCore(reportPath, recoverFromJournalPath: journalPath);
    }

    internal static bool TryParseJournal(
        Stream journalStream,
        FanReferenceIdentity expectedSignature,
        out ZpcFanProbeTransaction.ProbePlan? plan,
        out string failureReason)
    {
        plan = null;
        failureReason = string.Empty;

        try
        {
            if (journalStream.CanSeek && journalStream.Length > MaxJournalBytes)
            {
                failureReason = $"Recovery journal exceeds the maximum allowed size ({MaxJournalBytes} bytes).";
                return false;
            }

            RecoveryJournal? journal = JsonSerializer.Deserialize<RecoveryJournal>(journalStream, JsonOptions);
            if (journal is null)
            {
                failureReason = "Recovery journal could not be deserialized.";
                return false;
            }

            if (journal.Signature != expectedSignature ||
                journal.WmiMode != ZpcFanProbeTransaction.TurboWmiMode ||
                journal.Fanm != ZpcFanProbeTransaction.TurboFanmSlot ||
                journal.ChipId != ExpectedChipId)
            {
                failureReason = "Recovery journal hardware identity, mode, FANM slot, or chip ID does not match.";
                return false;
            }

            byte[] baseline = Convert.FromHexString(journal.BaselineHex);
            if (!ZpcFanProbeTransaction.TryPlanTurboCpuProbe(
                    baseline,
                    journal.WmiMode,
                    journal.Fanm,
                    journal.VariantBit,
                    journal.StageIndex,
                    out ZpcFanProbeTransaction.ProbePlan? verifiedPlan,
                    out string planError) ||
                verifiedPlan is null)
            {
                failureReason = $"Recovery journal baseline did not verify: {planError}";
                return false;
            }

            if (journal.Address != verifiedPlan.Address ||
                journal.OriginalByte != verifiedPlan.OriginalByte ||
                journal.ProposedByte != verifiedPlan.ProposedByte)
            {
                failureReason = "Recovery journal address or byte values do not match the deterministic PH16-73 factory probe plan.";
                return false;
            }

            plan = verifiedPlan;
            return true;
        }
        catch (Exception ex) when (ex is IOException or JsonException or ArgumentException or FormatException)
        {
            failureReason = $"Could not read recovery journal: {ex.Message}";
            return false;
        }
    }

    private static int ExecuteCore(string reportPath, string? recoverFromJournalPath)
    {
        var samples = new List<object>();
        var writes = new List<object>();
        var snapshots = new List<object>();
        var failures = new List<string>();

        string journalPath = recoverFromJournalPath ?? Path.ChangeExtension(reportPath, ".recovery.json");
        var probe = new SystemHardwareDiagnosticsProbe();
        var signature = new FanReferenceIdentity(
            SanitizeText(probe.ReadModel()),
            SanitizeText(probe.ReadBiosVersion()),
            SanitizeText(probe.ReadEcFirmwareVersion()));

        ZpcFanProbeTransaction.Result result = ExecuteTransaction(
            signature,
            journalPath,
            recoverFromJournalPath,
            samples,
            writes,
            snapshots,
            failures);

        var reportPayload = new
        {
            workflow = recoverFromJournalPath is null ? "zpc-fan-write-validation" : "zpc-fan-journal-recovery",
            timestampUtc = DateTime.UtcNow.ToString("O"),
            signature,
            expectedChipId = $"0x{ExpectedChipId:X4}",
            thermalCeilingCelsius = ZpcFanProbeTransaction.MaxSafeTemperatureCelsius,
            plan = result.Plan is null ? null : new
            {
                wmiMode = $"0x{result.Plan.WmiMode:X2}",
                fanm = result.Plan.Fanm,
                variantBit = result.Plan.VariantBit,
                stageIndex = result.Plan.StageIndex,
                address = $"0x{result.Plan.Address:X4}",
                tableOffset = result.Plan.TableOffset,
                originalByte = $"0x{result.Plan.OriginalByte:X2}",
                proposedByte = $"0x{result.Plan.ProposedByte:X2}",
                originalCpuRpm = result.Plan.OriginalCpuRpm,
                proposedCpuRpm = result.Plan.ProposedCpuRpm,
                nextStageCpuRpm = result.Plan.NextStageCpuRpm
            },
            result = new
            {
                result.WriteVerified,
                result.SamplingCompleted,
                result.Restored,
                result.Detail
            },
            samples,
            writes,
            snapshots,
            failures
        };

        using (var reportStream = new FileStream(reportPath, FileMode.CreateNew, FileAccess.Write, FileShare.Read))
        using (var writer = new StreamWriter(reportStream))
        {
            writer.WriteLine(JsonSerializer.Serialize(reportPayload, JsonOptions));
            writer.Flush();
        }

        if (result.Restored && File.Exists(journalPath))
        {
            try { File.Delete(journalPath); }
            catch (IOException) { /* Report already records verified restoration. */ }
        }

        bool succeeded = result.Restored &&
            (recoverFromJournalPath is not null || (result.WriteVerified && result.SamplingCompleted));
        return succeeded ? 0 : 1;
    }

    private static ZpcFanProbeTransaction.Result ExecuteTransaction(
        FanReferenceIdentity signature,
        string journalPath,
        string? recoverFromJournalPath,
        List<object> samples,
        List<object> writes,
        List<object> snapshots,
        List<string> failures)
    {
        if (!ZpcFanReference.Matches(signature))
            return new(false, false, false, "Requires Predator PH16-73 with BIOS V1.53 and ZPC EC 1.05.");

        if (OtherControllersRunning())
            return new(false, false, false, "Another fan-control application is running (exit PreySense, PredatorSense, and NitroSense first).");

        using var wmi = new WmiController();
        PreySenseDriverBackend? backend = CpuDriverRuntime.Backend;
        if (backend is null)
            return new(false, false, false, CpuDriverRuntime.Status);

        bool Fail(string reason)
        {
            failures.Add(reason);
            return false;
        }

        bool ReadSelectorState(out byte wmiMode, out byte fanm, out int variantBit, out byte stage)
        {
            wmiMode = 0;
            fanm = 0;
            variantBit = 0;
            stage = 0;

            if (!wmi.TryGetPowerProfileWmi(out wmiMode) || wmiMode != ZpcFanProbeTransaction.TurboWmiMode)
                return Fail($"Turbo mode did not verify (expected 0x{ZpcFanProbeTransaction.TurboWmiMode:X2}, read 0x{wmiMode:X2}).");

            if (!backend.TryReadIteEcChipId(out ushort chipId, out _, out _) || chipId != ExpectedChipId)
                return Fail($"Expected ITE EC chip 0x{ExpectedChipId:X4} (read 0x{chipId:X4}).");

            if (!backend.TryReadIteEcXramByte(ZpcFanProbeTransaction.FanmAddress, out fanm, out string detail))
                return Fail(detail);
            if (fanm != ZpcFanProbeTransaction.TurboFanmSlot)
                return Fail($"Expected Turbo FANM slot {ZpcFanProbeTransaction.TurboFanmSlot}, read {fanm}.");

            if (!backend.TryReadIteEcXramByte(ZpcFanProbeTransaction.VariantSelectorAddress, out byte variantByte, out detail))
                return Fail(detail);
            variantBit = variantByte & 0x01;

            if (!backend.TryReadIteEcXramByte(ZpcFanProbeTransaction.FanStageAddress, out stage, out detail))
                return Fail(detail);

            return true;
        }

        ZpcFanProbeTransaction.Snapshot? ReadCoherent()
        {
            if (!ReadSelectorState(out byte wmiMode, out byte fanm, out int variantBit, out byte stageBefore))
                return null;

            var first = new byte[ZpcFanProbeTransaction.TableSizeBytes];
            var second = new byte[ZpcFanProbeTransaction.TableSizeBytes];
            if (!backend.TryReadIteEcXramBytes(ZpcFanProbeTransaction.TableBaseAddress, first, out string detail) ||
                !backend.TryReadIteEcXramBytes(ZpcFanProbeTransaction.TableBaseAddress, second, out detail))
            {
                Fail(detail);
                return null;
            }

            if (!ReadSelectorState(out byte wmiAfter, out byte fanmAfter, out int variantAfter, out byte stageAfter))
                return null;

            if (wmiAfter != wmiMode || fanmAfter != fanm || variantAfter != variantBit ||
                stageAfter != stageBefore || !first.AsSpan().SequenceEqual(second))
            {
                Fail($"121-byte EC snapshot changed during dual-read (stage {stageBefore}->{stageAfter}, variant {variantBit}->{variantAfter}).");
                return null;
            }

            snapshots.Add(new
            {
                wmiMode = $"0x{wmiMode:X2}",
                fanm,
                variantBit,
                stage = stageBefore,
                table121Hex = Convert.ToHexStringLower(first)
            });

            return new ZpcFanProbeTransaction.Snapshot(wmiMode, fanm, variantBit, stageBefore, first);
        }

        bool Sample(string phase)
        {
            bool onAc = wmi.TryGetPowerStatus(out bool acState, out _) && acState;
            EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, signature.Model, out var thermal);
            int? cpuTemp = SelectTemperature(wmi.CpuTemp, thermal.CpuTempC);
            int? gpuTemp = SelectTemperature(wmi.GpuTemp, thermal.GpuTempC);
            int? cpuRpm = thermal.CpuRpm;
            int? gpuRpm = thermal.GpuRpm;

            samples.Add(new
            {
                phase,
                onAc,
                cpuTempC = cpuTemp,
                gpuTempC = gpuTemp,
                cpuRpm,
                gpuRpm,
                ecStage = thermal.FanStage,
                dgpuActive = thermal.DgpuActive
            });

            if (!onAc)
                return Fail($"{phase}: AC power did not verify.");

            if (!ZpcFanProbeTransaction.IsThermalSafe(cpuTemp, gpuTemp))
                return Fail($"{phase}: temperature missing or reached >= {ZpcFanProbeTransaction.MaxSafeTemperatureCelsius} °C safety ceiling (CPU={cpuTemp?.ToString() ?? "null"}, GPU={gpuTemp?.ToString() ?? "null"}).");

            if (cpuRpm is null or <= 0 or >= 10000 || (gpuRpm is not null && (gpuRpm < 0 || gpuRpm >= 10000)))
                return Fail($"{phase}: tachometer reading missing or out of range (CPU={cpuRpm?.ToString() ?? "null"}, GPU={gpuRpm?.ToString() ?? "null"}).");

            return true;
        }

        if (!wmi.BothFansReadBackAuto() || (recoverFromJournalPath is null && !Sample("baseline")))
            return new(false, false, false, "Both fans must be in OEM Auto on AC power with valid telemetry below 90 °C.");

        bool WriteByte(ZpcFanProbeTransaction.ProbePlan plan, bool applying)
        {
            byte value = applying ? plan.ProposedByte : plan.OriginalByte;
            byte[] expectedBefore = applying ? plan.Baseline121 : plan.Expected121;

            if (applying)
            {
                PersistRecoveryJournal(journalPath, signature, plan);
            }

            string detail = "Pre-write safety checks failed.";
            bool preconditionsOk =
                plan.TableOffset >= ZpcFanProbeTransaction.RecordSize &&
                plan.TableOffset < ZpcFanTableCompiler.WritableStageBytes &&
                !OtherControllersRunning() &&
                wmi.BothFansReadBackAuto() &&
                (!applying || (Sample("prewrite") && wmi.BothFansReadBackAuto())) &&
                ReadCoherent() is { } fresh &&
                fresh.WmiMode == plan.WmiMode &&
                fresh.Fanm == plan.Fanm &&
                fresh.VariantBit == plan.VariantBit &&
                (!applying || fresh.ActiveStage == plan.StageIndex) &&
                fresh.Table121.AsSpan().SequenceEqual(expectedBefore);

            bool success = preconditionsOk &&
                backend.TryWriteIteEcXramBytes(plan.Address, [value], out detail, requiredChipId: ExpectedChipId);

            writes.Add(new
            {
                action = applying ? "apply" : "restore",
                address = $"0x{plan.Address:X4}",
                value = $"0x{value:X2}",
                success,
                detail
            });

            if (!success)
                Fail($"EC write ({(applying ? "apply" : "restore")}) at 0x{plan.Address:X4} failed: {detail}");

            return success;
        }

        if (recoverFromJournalPath is not null)
        {
            using FileStream stream = File.OpenRead(recoverFromJournalPath);
            if (!TryParseJournal(stream, signature, out ZpcFanProbeTransaction.ProbePlan? journalPlan, out string parseError) ||
                journalPlan is null)
            {
                return new(false, false, false, parseError);
            }

            bool restored = ZpcFanProbeTransaction.Restore(
                ReadCoherent,
                p => WriteByte(p, applying: false),
                journalPlan);

            return new(
                WriteVerified: false,
                SamplingCompleted: false,
                Restored: restored,
                Detail: restored
                    ? "Factory 121-byte PH16-73 table verified."
                    : "Current 121-byte table did not qualify for journal recovery or exact restoration did not verify.",
                Plan: journalPlan);
        }

        bool ObserveWhileSafe(ZpcFanProbeTransaction.ProbePlan plan)
        {
            var timer = Stopwatch.StartNew();
            while (timer.Elapsed < SampleDuration)
            {
                if (OtherControllersRunning())
                    return Fail("Another fan-control application started during sampling.");
                if (!ReadSelectorState(out byte mode, out byte fanm, out int variantBit, out byte stage))
                    return false;
                if (mode != plan.WmiMode || fanm != plan.Fanm || variantBit != plan.VariantBit || stage != plan.StageIndex)
                    return Fail($"EC state changed during sampling (stage {plan.StageIndex}->{stage}, variant {plan.VariantBit}->{variantBit}).");
                if (!wmi.BothFansReadBackAuto())
                    return Fail("OEM Auto fan ownership changed during sampling.");
                if (!Sample("modified"))
                    return false;
                Thread.Sleep(SampleInterval);
            }

            return true;
        }

        return ZpcFanProbeTransaction.Run(
            ReadCoherent,
            p => WriteByte(p, applying: true),
            p => WriteByte(p, applying: false),
            ObserveWhileSafe);
    }

    private static void PersistRecoveryJournal(
        string journalPath,
        FanReferenceIdentity signature,
        ZpcFanProbeTransaction.ProbePlan plan)
    {
        var journal = new RecoveryJournal(
            Signature: signature,
            WmiMode: plan.WmiMode,
            Fanm: plan.Fanm,
            VariantBit: plan.VariantBit,
            StageIndex: plan.StageIndex,
            ChipId: ExpectedChipId,
            Address: plan.Address,
            OriginalByte: plan.OriginalByte,
            ProposedByte: plan.ProposedByte,
            BaselineHex: Convert.ToHexStringLower(plan.Baseline121),
            CreatedUtc: DateTime.UtcNow.ToString("O"));

        using var stream = new FileStream(journalPath, FileMode.CreateNew, FileAccess.Write, FileShare.None);
        JsonSerializer.Serialize(stream, journal, JsonOptions);
        stream.Flush(flushToDisk: true);
    }

    internal static int? SelectTemperature(int wmiTempC, int? ecTempC)
    {
        int? validWmi = wmiTempC is > 0 and <= 125 ? wmiTempC : null;
        int? validEc = ecTempC is > 0 and <= 125 ? ecTempC : null;
        return validWmi.HasValue && validEc.HasValue
            ? Math.Max(validWmi.Value, validEc.Value)
            : validWmi ?? validEc;
    }

    private static string? FindLatestPendingJournal(string directory)
    {
        if (!Directory.Exists(directory))
            return null;

        return Directory.EnumerateFiles(directory, "zpc-fan-*.recovery.json")
            .OrderByDescending(File.GetLastWriteTimeUtc)
            .FirstOrDefault();
    }

    private static string SanitizeText(string? value) =>
        string.IsNullOrWhiteSpace(value) ? "Unknown" : value.Trim();

    private static bool OtherControllersRunning()
    {
        Process[] processes = Process.GetProcesses();
        try
        {
            return processes.Any(process => process.Id != Environment.ProcessId &&
                (process.ProcessName.StartsWith("PreySense", StringComparison.OrdinalIgnoreCase) ||
                 process.ProcessName.StartsWith("PredatorSense", StringComparison.OrdinalIgnoreCase) ||
                 process.ProcessName.StartsWith("NitroSense", StringComparison.OrdinalIgnoreCase)));
        }
        finally
        {
            foreach (Process process in processes)
                process.Dispose();
        }
    }
}
