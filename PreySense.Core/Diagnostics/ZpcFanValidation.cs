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
/// Executable, bounded, self-restoring two-phase native EC write &amp; physical RPM response validation workflow
/// (plus strictly read-only ACTP adapter diagnostics) for Predator PH16-73 (Emira_ARX, BIOS V1.53, ZPC EC 1.05, ITE 0x5570).
/// </summary>
public static class ZpcFanValidation
{
    public const string ValidateFlag = "--validate-zpc-fan-write";
    public const string RecoverFlag = "--recover-zpc-fan-write";
    public const string DiagnoseActpFlag = "--diagnose-zpc-actp";
    public const string ValidateActpWriteFlag = "--validate-zpc-actp-write";
    public const string ApplyActpDownshiftFlag = "--apply-zpc-actp-downshift";
    public const string RecoverActpWriteFlag = "--recover-zpc-actp-write";
    public const string ConfirmFlag = "--confirm-experimental-write";
    public const ushort ExpectedChipId = 0x5570;

    private const string SingleInstanceMutexName = "PreySenseApp_Unique_System_Mutex_999";
    private const int MaxJournalBytes = 4096;

    // Phase 1 (+50 RPM write-acceptance) and Phase 2 (+500..+1,000 RPM response) sampling windows.
    private static readonly TimeSpan SampleInterval = TimeSpan.FromMilliseconds(250);
    private static readonly TimeSpan Phase1BaselineDuration = TimeSpan.FromSeconds(2);
    private static readonly TimeSpan Phase1ModifiedDuration = TimeSpan.FromSeconds(4);
    private static readonly TimeSpan Phase1RestoredDuration = TimeSpan.FromSeconds(2);
    private static readonly TimeSpan Phase2BaselineDuration = TimeSpan.FromSeconds(8);
    private static readonly TimeSpan Phase2ModifiedDuration = TimeSpan.FromSeconds(15);
    private static readonly TimeSpan Phase2RestoredDuration = TimeSpan.FromSeconds(10);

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
        string CreatedUtc,
        string? PhaseName = null,
        string? OriginalBytesHex = null,
        string? ProposedBytesHex = null);

    /// <summary>
    /// Handles PH16-73 experimental validation and read-only adapter diagnostic CLI flags.
    /// Returns <see langword="false"/> if the arguments are unrelated so the host application can continue normal startup.
    /// </summary>
    public static bool TryHandleCliArgs(string[]? args, out int exitCode, string? baseDirectory = null)
    {
        exitCode = 0;
        if (args is null || args.Length == 0)
            return false;

        bool isValidate = args[0].Equals(ValidateFlag, StringComparison.OrdinalIgnoreCase);
        bool isRecover = args[0].Equals(RecoverFlag, StringComparison.OrdinalIgnoreCase);
        bool isDiagnoseActp = args[0].Equals(DiagnoseActpFlag, StringComparison.OrdinalIgnoreCase);
        if (!isValidate && !isRecover && !isDiagnoseActp)
            return false;

        string rootDir = string.IsNullOrWhiteSpace(baseDirectory) ? AppContext.BaseDirectory : baseDirectory;

        if (isDiagnoseActp)
        {
            if (args.Length != 1)
            {
                exitCode = 2;
                return true;
            }

            string actpReportPath = Path.Combine(rootDir, $"zpc-actp-{Guid.NewGuid():N}.json");
            try
            {
                exitCode = RunReadOnlyActpDiagnostic(actpReportPath);
                return true;
            }
            finally
            {
                CpuDriverRuntime.Dispose();
            }
        }

        if (args.Length < 2 || !args[1].Equals(ConfirmFlag, StringComparison.OrdinalIgnoreCase))
        {
            exitCode = 2;
            return true;
        }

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

    public const string ValidateMacanActpFlag = "--validate-macan-actp-write";
    public const string RecoverMacanActpFlag = "--recover-macan-actp-write";
    private const string ConfirmMacanAdapterFlag = "--confirm-factory-barrel-330w-or-higher";

    public static bool IsActpWriteCommand(string? command) =>
        string.Equals(command, ValidateActpWriteFlag, StringComparison.OrdinalIgnoreCase) ||
        string.Equals(command, ApplyActpDownshiftFlag, StringComparison.OrdinalIgnoreCase) ||
        string.Equals(command, RecoverActpWriteFlag, StringComparison.OrdinalIgnoreCase) ||
        string.Equals(command, ValidateMacanActpFlag, StringComparison.OrdinalIgnoreCase) ||
        string.Equals(command, RecoverMacanActpFlag, StringComparison.OrdinalIgnoreCase);

    public static int RunActpWriteCommand(string[] args, string? baseDirectory = null)
    {
        if (args.Length < 2 || !IsActpWriteCommand(args[0]) ||
            !args[1].Equals(ConfirmFlag, StringComparison.OrdinalIgnoreCase))
            return 2;

        bool macanRecovery = args[0].Equals(RecoverMacanActpFlag, StringComparison.OrdinalIgnoreCase);
        bool macan = macanRecovery || args[0].Equals(ValidateMacanActpFlag, StringComparison.OrdinalIgnoreCase);
#if !PREYSENSE_EXPERIMENTAL
        if (macan) return 2;
#endif
        if (macan && (args.Length < 3 || args[^1] != ConfirmMacanAdapterFlag))
            return 2;

        bool recovery = macanRecovery || args[0].Equals(RecoverActpWriteFlag, StringComparison.OrdinalIgnoreCase);
        bool keepApplied = args[0].Equals(ApplyActpDownshiftFlag, StringComparison.OrdinalIgnoreCase);
        int watts = 0;
        int count = args.Length - (macan ? 1 : 0);
        if (recovery ? count != 2 : count != 3 ||
            !int.TryParse(args[2], out watts) || watts is not (180 or 230) || (macan && watts != 230))
            return 2;

        using var mutex = new Mutex(initiallyOwned: true, SingleInstanceMutexName, out bool ownsMutex);
        if (!ownsMutex)
            return 3;

        try
        {
            return RunActpWrite(recovery, keepApplied, watts, macan, baseDirectory ?? AppContext.BaseDirectory);
        }
        finally
        {
            CpuDriverRuntime.Dispose();
            mutex.ReleaseMutex();
        }
    }

    private static int RunActpWrite(bool recovery, bool keepApplied, int watts, bool macan, string directory)
    {
        string platform = macan ? "macan" : "zpc";
        var descriptor = macan ? AdapterPowerLimitService.MacanActpProfile : null;
        string journalPath = Path.Combine(directory, $"{platform}-actp.recovery.json");
        string reportPath = Path.Combine(directory, $"{platform}-actp-validation-{Guid.NewGuid():N}.json");
        var probe = new SystemHardwareDiagnosticsProbe();
        var signature = new FanReferenceIdentity(
            SanitizeText(probe.ReadModel()),
            SanitizeText(probe.ReadBiosVersion()),
            SanitizeText(probe.ReadEcFirmwareVersion()));
        string motherboard = SanitizeText(probe.ReadMotherboard());
        if (macan) signature = signature with { BoardProduct = motherboard };
        var observations = new List<ReadOnlyActpDiagnosticSnapshot>();
        bool createdJournal = false;

        AdapterPowerLimitService.ZpcActpProbeResult result = Execute();

        WriteJsonReport(reportPath, new
        {
            workflow = recovery ? $"{platform}-actp-recovery" :
                keepApplied ? $"{platform}-actp-explicit-downshift" : $"{platform}-actp-write-qualification",
            timestampUtc = DateTime.UtcNow.ToString("O"),
            signature,
            motherboard,
            requestedWatts = recovery ? (int?)null : watts,
            result,
            observations,
            permanentWritesQualified = false
        });

        if (result.Restored || (createdJournal && !result.WriteAttempted))
            TryDeleteFile(journalPath);

        bool succeeded = recovery ? result.Restored :
            result.Applied && (keepApplied || result.Restored);
        return succeeded ? 0 : 1;

        AdapterPowerLimitService.ZpcActpProbeResult Execute()
        {
            if (recovery != File.Exists(journalPath))
                return new(false, false, recovery
                    ? "No pending ACTP recovery journal."
                    : "Recover the pending ZPC ACTP journal before starting another probe.");

            bool matches = macan
                ? MacanFanReference.Matches(signature)
                : ZpcFanReference.Matches(signature) && string.Equals(motherboard, "Emira_ARX", StringComparison.OrdinalIgnoreCase);
            if (!matches)
                return new(false, false, macan
                    ? "Requires Predator PHN16-73, Macan_ARX, BIOS V1.28 and EC 1.08."
                    : "Requires Predator PH16-73, Emira_ARX and ZPC EC 1.05.");

            if (OtherControllersRunning())
                return new(false, false, "Exit PreySense, PredatorSense and NitroSense before testing.");

            var backend = CpuDriverRuntime.Backend;
            if (backend is null)
                return new(false, false, CpuDriverRuntime.Status);

            if (!backend.TryReadIteEcChipId(out ushort chipId, out _, out _) || chipId != ExpectedChipId)
                return new(false, false, $"Expected ITE EC chip 0x{ExpectedChipId:X4} (read 0x{chipId:X4}).");

            ReadOnlyActpDiagnosticSnapshot? Read()
            {
                if (!EcDiagnosticsReader.TryReadZpcActpDiagnostic(backend, signature.Model, out var snapshot, descriptor))
                    return null;

                observations.Add(snapshot);
                return snapshot;
            }

            static void WaitForStaging() => Thread.Sleep(100);

            if (!recovery)
            {
                void SaveJournal(AdapterPowerLimitService.ZpcActpJournal candidate)
                {
                    using var stream = new FileStream(journalPath, FileMode.CreateNew, FileAccess.Write, FileShare.None);
                    JsonSerializer.Serialize(stream, new ActpRecoveryJournal(signature, candidate), JsonOptions);
                    stream.Flush(flushToDisk: true);
                    createdJournal = true;
                }

                return keepApplied
                    ? AdapterPowerLimitService.ApplyZpcActpDownshift(backend, watts, Read, SaveJournal, WaitForStaging)
                    : AdapterPowerLimitService.ProbeZpcActp(backend, watts, Read, SaveJournal, WaitForStaging, descriptor);
            }

            ActpRecoveryJournal? journal;
            using (var stream = File.OpenRead(journalPath))
            {
                if (stream.Length is 0 or > MaxJournalBytes)
                    return new(false, false, "Invalid ACTP recovery journal length.");

                try { journal = JsonSerializer.Deserialize<ActpRecoveryJournal>(stream, JsonOptions); }
                catch (JsonException) { return new(false, false, "Invalid ACTP recovery journal."); }
            }

            if (journal?.Probe is null || journal.Signature != signature)
                return new(false, false, "ACTP recovery journal does not match the current hardware identity.");

            return AdapterPowerLimitService.RecoverZpcActp(backend, journal.Probe, Read, WaitForStaging, descriptor);
        }
    }

    private sealed record ActpRecoveryJournal(
        FanReferenceIdentity Signature, AdapterPowerLimitService.ZpcActpJournal Probe);

    /// <summary>
    /// Runs a strictly read-only PH16-73 (ZPC EC) ACTP &amp; adapter power diagnostic capture and writes a sanitized JSON report.
    /// Never writes to EC ERAM/XRAM or changes adapter limits.
    /// </summary>
    public static int RunReadOnlyActpDiagnostic(string reportPath)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(reportPath);

        var probe = new SystemHardwareDiagnosticsProbe();
        string model = SanitizeText(probe.ReadModel());
        var signature = new FanReferenceIdentity(
            model,
            SanitizeText(probe.ReadBiosVersion()),
            SanitizeText(probe.ReadEcFirmwareVersion()));

        PreySenseDriverBackend? backend = CpuDriverRuntime.Backend;
        ReadOnlyActpDiagnosticProfile? readOnlyProfile =
            AdapterPowerLimitService.TryGetReadOnlyDiagnosticProfile(model, out var candidate)
            && candidate.ModelId == "PH16-73"
                ? candidate
                : null;
        bool probed = false;
        ReadOnlyActpDiagnosticSnapshot? snapshot = null;
        string detail;

        if (backend is null)
        {
            detail = CpuDriverRuntime.Status;
        }
        else if (readOnlyProfile is null)
        {
            detail = $"Model '{model}' does not match the read-only Predator PH16-73 ZPC ACTP diagnostic profile.";
        }
        else
        {
            probed = EcDiagnosticsReader.TryReadZpcActpDiagnostic(backend, model, out var captured);
            if (probed)
            {
                snapshot = captured;
                detail = captured.Status;
            }
            else
            {
                detail = "Could not verify Predator ERM4 signature or read ZPC ACTP diagnostic registers.";
            }
        }

        var payload = new
        {
            workflow = "zpc-actp-readonly-diagnostic",
            timestampUtc = DateTime.UtcNow.ToString("O"),
            signature,
            isWritable = false,
            writableProfileMatched = AdapterPowerLimitService.TryGetProfile(model, out _),
            readOnlyProfile = readOnlyProfile is null ? null : new
            {
                readOnlyProfile.ModelId,
                readOnlyProfile.PlatformName,
                readOnlyProfile.RegisterName,
                eramBase = $"0x{readOnlyProfile.EramBaseAddress:X8}",
                liveActpAddress = $"0x{readOnlyProfile.ActpPhysicalAddress:X8}",
                bootPolicyAddress = $"0x{readOnlyProfile.BootPolicyWattageXramAddress:X4}",
                chargerStagingAddress = $"0x{readOnlyProfile.ChargerInputCurrentXramAddress:X4}",
                readOnlyProfile.AllowWrites,
                readOnlyProfile.NominalPresets,
                readOnlyProfile.Notes
            },
            probed,
            detail,
            snapshot = snapshot is null ? null : new
            {
                snapshot.ModelId,
                snapshot.PlatformName,
                liveActpAddress = $"0x{snapshot.ActpPhysicalAddress:X8}",
                rawActpCode = snapshot.RawActpCode.HasValue ? $"0x{snapshot.RawActpCode.Value:X2}" : null,
                bootPolicyAdapterWatts = snapshot.BootPolicyAdapterWatts,
                chargerInputCurrentRegister = snapshot.ChargerInputCurrentRegister,
                powerInlet = snapshot.PowerInlet is { } inlet ? new
                {
                    inlet.Supported,
                    inletKind = inlet.Inlet.ToString(),
                    rawSourceCode = inlet.RawSourceCode.HasValue ? $"0x{inlet.RawSourceCode.Value:X2}" : null,
                    rawSourceMirror = inlet.RawSourceMirror.HasValue ? $"0x{inlet.RawSourceMirror.Value:X2}" : null,
                    inlet.SourceMirrorMatches,
                    inlet.Port0Attached,
                    inlet.Port1Attached,
                    pdContractWatts = inlet.Contract.NegotiatedWatts
                } : null,
                snapshot.IsWritable,
                snapshot.Status
            }
        };

        using (var reportStream = new FileStream(reportPath, FileMode.CreateNew, FileAccess.Write, FileShare.Read))
        using (var writer = new StreamWriter(reportStream))
        {
            writer.WriteLine(JsonSerializer.Serialize(payload, JsonOptions));
            writer.Flush();
        }

        return probed ? 0 : 1;
    }

    /// <summary>Executes the automated two-phase PH16-73 Turbo EC write &amp; RPM response validation and emits one consolidated JSON report.</summary>
    public static int Run(string reportPath)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(reportPath);
        return ExecuteCore(reportPath, recoverFromJournalPath: null);
    }

    /// <summary>Recovers an interrupted PH16-73 validation run (Phase 1 or Phase 2) from its persisted recovery journal.</summary>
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
            bool isPhase2 = string.Equals(journal.PhaseName, "phase2-rpm-response", StringComparison.OrdinalIgnoreCase)
                || (!string.IsNullOrWhiteSpace(journal.ProposedBytesHex) && journal.ProposedBytesHex.Length == 4);

            bool planned = isPhase2
                ? ZpcFanProbeTransaction.TryPlanTurboCpuResponseProbe(
                    baseline, journal.WmiMode, journal.Fanm, journal.VariantBit, journal.StageIndex,
                    out plan, out string planError)
                : ZpcFanProbeTransaction.TryPlanTurboCpuProbe(
                    baseline, journal.WmiMode, journal.Fanm, journal.VariantBit, journal.StageIndex,
                    out plan, out planError);

            if (!planned || plan is null)
            {
                failureReason = $"Recovery journal baseline did not verify: {planError}";
                return false;
            }

            byte[] journalOrig = !string.IsNullOrWhiteSpace(journal.OriginalBytesHex)
                ? Convert.FromHexString(journal.OriginalBytesHex)
                : [journal.OriginalByte];
            byte[] journalProp = !string.IsNullOrWhiteSpace(journal.ProposedBytesHex)
                ? Convert.FromHexString(journal.ProposedBytesHex)
                : [journal.ProposedByte];

            if (journal.Address != plan.Address ||
                !journalOrig.AsSpan().SequenceEqual(plan.OriginalBytes) ||
                !journalProp.AsSpan().SequenceEqual(plan.ProposedBytes))
            {
                failureReason = "Recovery journal address or byte values do not match the deterministic PH16-73 factory probe plan.";
                plan = null;
                return false;
            }

            return true;
        }
        catch (Exception ex) when (ex is IOException or JsonException or ArgumentException or FormatException)
        {
            failureReason = $"Could not read recovery journal: {ex.Message}";
            return false;
        }
    }

    private sealed class PhaseTelemetryCollector
    {
        public List<object> Samples { get; } = [];
        public List<object> Writes { get; } = [];
        public List<object> Snapshots { get; } = [];
        public List<int> BaselineCpuRpms { get; } = [];
        public List<int> ModifiedCpuRpms { get; } = [];
        public List<int> RestoredCpuRpms { get; } = [];
    }

    private static object? FormatPlan(ZpcFanProbeTransaction.ProbePlan? plan) => plan is null ? null : new
    {
        plan.PhaseName,
        wmiMode = $"0x{plan.WmiMode:X2}",
        fanm = plan.Fanm,
        variantBit = plan.VariantBit,
        stageIndex = plan.StageIndex,
        address = $"0x{plan.Address:X4}",
        tableOffset = plan.TableOffset,
        byteLength = plan.ByteLength,
        originalBytesHex = Convert.ToHexStringLower(plan.OriginalBytes),
        proposedBytesHex = Convert.ToHexStringLower(plan.ProposedBytes),
        originalCpuRpm = plan.OriginalCpuRpm,
        proposedCpuRpm = plan.ProposedCpuRpm,
        deltaCpuRpm = plan.DeltaCpuRpm,
        nextStageCpuRpm = plan.NextStageCpuRpm,
        steps = plan.Steps.Select(s => new
        {
            s.StepIndex,
            address = $"0x{s.Address:X4}",
            s.TableOffset,
            originalByteHex = $"{s.OriginalByte:x2}",
            proposedByteHex = $"{s.ProposedByte:x2}",
            s.ResultingCpuRpm
        })
    };

    private static object FormatPhaseReport(ZpcFanProbeTransaction.Result result, PhaseTelemetryCollector telemetry) => new
    {
        plan = FormatPlan(result.Plan),
        result = new
        {
            result.WriteAttempted,
            result.WriteVerified,
            result.MutationPersisted,
            result.SamplingCompleted,
            result.MeasurableRpmResponse,
            result.Restored,
            result.PhaseSucceeded,
            result.Detail
        },
        rpmResponse = result.RpmResponse,
        samples = telemetry.Samples,
        writes = telemetry.Writes,
        snapshots = telemetry.Snapshots
    };

    private static int ExecuteCore(string reportPath, string? recoverFromJournalPath)
    {
        var phase1Telemetry = new PhaseTelemetryCollector();
        var phase2Telemetry = new PhaseTelemetryCollector();
        var failures = new List<string>();

        string journalPath = recoverFromJournalPath ?? Path.ChangeExtension(reportPath, ".recovery.json");
        var probe = new SystemHardwareDiagnosticsProbe();
        var signature = new FanReferenceIdentity(
            SanitizeText(probe.ReadModel()),
            SanitizeText(probe.ReadBiosVersion()),
            SanitizeText(probe.ReadEcFirmwareVersion()));

        if (recoverFromJournalPath is not null)
        {
            ZpcFanProbeTransaction.Result recoveryResult = ExecuteRecovery(
                signature, recoverFromJournalPath, phase1Telemetry, failures);

            var recoveryPayload = new
            {
                workflow = "zpc-fan-journal-recovery",
                timestampUtc = DateTime.UtcNow.ToString("O"),
                signature,
                expectedChipId = $"0x{ExpectedChipId:X4}",
                thermalCeilingCelsius = ZpcFanProbeTransaction.MaxSafeTemperatureCelsius,
                recovery = FormatPhaseReport(recoveryResult, phase1Telemetry),
                failures
            };

            WriteJsonReport(reportPath, recoveryPayload);
            if (recoveryResult.Restored && File.Exists(journalPath))
                TryDeleteFile(journalPath);
            return recoveryResult.Restored ? 0 : 1;
        }

        ZpcFanProbeTransaction.TwoPhaseResult twoPhase = ExecuteTwoPhase(
            signature, journalPath, phase1Telemetry, phase2Telemetry, failures);

        var reportPayload = new
        {
            workflow = "zpc-fan-two-phase-validation",
            timestampUtc = DateTime.UtcNow.ToString("O"),
            signature,
            expectedChipId = $"0x{ExpectedChipId:X4}",
            thermalCeilingCelsius = ZpcFanProbeTransaction.MaxSafeTemperatureCelsius,
            overall = new
            {
                phase1Passed = twoPhase.Phase1WriteVerification.PhaseSucceeded,
                twoPhase.Phase2Attempted,
                phase2Passed = twoPhase.Phase2RpmResponse?.PhaseSucceeded ?? false,
                twoPhase.Phase2SkippedReason,
                twoPhase.AllRestored,
                measurableRpmResponse = twoPhase.Phase2RpmResponse?.MeasurableRpmResponse
                    ?? twoPhase.Phase1WriteVerification.MeasurableRpmResponse,
                twoPhase.Detail
            },
            phase1WriteVerification = FormatPhaseReport(twoPhase.Phase1WriteVerification, phase1Telemetry),
            phase2RpmResponse = twoPhase.Phase2RpmResponse is not null
                ? FormatPhaseReport(twoPhase.Phase2RpmResponse, phase2Telemetry)
                : new
                {
                    attempted = false,
                    skippedReason = twoPhase.Phase2SkippedReason
                },
            failures
        };

        WriteJsonReport(reportPath, reportPayload);
        if (twoPhase.AllRestored && File.Exists(journalPath))
            TryDeleteFile(journalPath);

        bool succeeded = twoPhase.AllRestored && twoPhase.Phase1WriteVerification.PhaseSucceeded &&
            (!twoPhase.Phase2Attempted || (twoPhase.Phase2RpmResponse?.PhaseSucceeded ?? false));
        return succeeded ? 0 : 1;
    }

    private static ZpcFanProbeTransaction.TwoPhaseResult ExecuteTwoPhase(
        FanReferenceIdentity signature,
        string journalPath,
        PhaseTelemetryCollector phase1Telemetry,
        PhaseTelemetryCollector phase2Telemetry,
        List<string> failures)
    {
        if (!ZpcFanReference.Matches(signature))
        {
            var denied = new ZpcFanProbeTransaction.Result(false, false, false, false, null, false,
                "Requires Predator PH16-73 with BIOS V1.53 and ZPC EC 1.05.");
            return new(denied, false, denied.Detail, null, true, denied.Detail);
        }

        if (OtherControllersRunning())
        {
            var busy = new ZpcFanProbeTransaction.Result(false, false, false, false, null, false,
                "Another fan-control application is running (exit PreySense, PredatorSense, and NitroSense first).");
            return new(busy, false, busy.Detail, null, true, busy.Detail);
        }

        using var wmi = new WmiController();
        PreySenseDriverBackend? backend = CpuDriverRuntime.Backend;
        if (backend is null)
        {
            var noBackend = new ZpcFanProbeTransaction.Result(false, false, false, false, null, false, CpuDriverRuntime.Status);
            return new(noBackend, false, CpuDriverRuntime.Status, null, true, CpuDriverRuntime.Status);
        }

        PhaseTelemetryCollector activeCollector = phase1Telemetry;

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

            var first = new byte[ZpcFanProbeTransaction.SnapshotSizeBytes];
            var second = new byte[ZpcFanProbeTransaction.SnapshotSizeBytes];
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
                Fail($"132-byte EC snapshot changed during dual-read (stage {stageBefore}->{stageAfter}, variant {variantBit}->{variantAfter}).");
                return null;
            }

            activeCollector.Snapshots.Add(new
            {
                wmiMode = $"0x{wmiMode:X2}",
                fanm,
                variantBit,
                stage = stageBefore,
                snapshot132Hex = Convert.ToHexStringLower(first),
                padding11Hex = Convert.ToHexStringLower(first.AsSpan(ZpcFanProbeTransaction.TableSizeBytes))
            });

            return new ZpcFanProbeTransaction.Snapshot(wmiMode, fanm, variantBit, stageBefore, first);
        }

        bool SampleOnce(PhaseTelemetryCollector collector, string phase, bool enforceSafety = true)
        {
            bool onAc = wmi.TryGetPowerStatus(out bool acState, out _) && acState;
            EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, signature.Model, out var thermal);
            int? cpuTemp = SelectTemperature(wmi.CpuTemp, thermal.CpuTempC);
            int? gpuTemp = SelectTemperature(wmi.GpuTemp, thermal.GpuTempC);
            int? cpuRpm = thermal.CpuRpm;
            int? gpuRpm = thermal.GpuRpm;
            bool? dgpuActive = thermal.DgpuActive;

            collector.Samples.Add(new
            {
                phase,
                timestampUtc = DateTime.UtcNow.ToString("O"),
                onAc,
                cpuTempC = cpuTemp,
                gpuTempC = gpuTemp,
                cpuRpm,
                gpuRpm,
                ecStage = thermal.FanStage,
                dgpuActive
            });

            if (enforceSafety)
            {
                if (!onAc)
                    return Fail($"{phase}: AC power did not verify.");

                if (!ZpcFanProbeTransaction.IsThermalSafe(cpuTemp, gpuTemp, dgpuActive))
                    return Fail($"{phase}: temperature missing (with dGPU not confirmed asleep) or reached >= {ZpcFanProbeTransaction.MaxSafeTemperatureCelsius} °C safety ceiling (CPU={cpuTemp?.ToString() ?? "null"}, GPU={gpuTemp?.ToString() ?? "null"}, dgpuActive={dgpuActive?.ToString() ?? "null"}).");

                if (cpuRpm is null or <= 0 or >= 10000 || (gpuRpm is not null && (gpuRpm < 0 || gpuRpm >= 10000)))
                    return Fail($"{phase}: tachometer reading missing or out of range (CPU={cpuRpm?.ToString() ?? "null"}, GPU={gpuRpm?.ToString() ?? "null"}).");
            }

            if (cpuRpm is > 0 and < 10000)
            {
                if (phase is "baseline" or "prewrite")
                    collector.BaselineCpuRpms.Add(cpuRpm.Value);
                else if (phase == "modified")
                    collector.ModifiedCpuRpms.Add(cpuRpm.Value);
                else if (phase == "restored")
                    collector.RestoredCpuRpms.Add(cpuRpm.Value);
            }

            return true;
        }

        bool SampleWindow(PhaseTelemetryCollector collector, string phase, TimeSpan duration, ZpcFanProbeTransaction.ProbePlan? plan = null, bool enforceSafety = true)
        {
            var timer = Stopwatch.StartNew();
            do
            {
                if (enforceSafety)
                {
                    if (OtherControllersRunning())
                        return Fail("Another fan-control application started during sampling.");
                    if (!wmi.BothFansReadBackAuto())
                        return Fail("OEM Auto fan ownership changed during sampling.");
                    if (plan is not null)
                    {
                        if (!ReadSelectorState(out byte mode, out byte fanm, out int variantBit, out byte stage))
                            return false;
                        if (mode != plan.WmiMode || fanm != plan.Fanm || variantBit != plan.VariantBit || stage != plan.StageIndex)
                            return Fail($"EC state changed during {phase} sampling (stage {plan.StageIndex}->{stage}, variant {plan.VariantBit}->{variantBit}).");
                    }
                }

                if (!SampleOnce(collector, phase, enforceSafety))
                    return false;

                if (timer.Elapsed >= duration)
                    break;
                Thread.Sleep(SampleInterval);
            }
            while (timer.Elapsed < duration);

            return true;
        }

        if (!wmi.BothFansReadBackAuto() || !SampleWindow(phase1Telemetry, "baseline", Phase1BaselineDuration))
        {
            var preFail = new ZpcFanProbeTransaction.Result(false, false, false, false, null, false,
                "Both fans must be in OEM Auto on AC power with valid telemetry below 90 °C.");
            return new(preFail, false, preFail.Detail, null, true, preFail.Detail);
        }

        bool WriteStep(
            ZpcFanProbeTransaction.ProbePlan plan,
            ZpcFanProbeTransaction.ByteWriteStep step,
            byte[] expectedBefore132,
            bool applying)
        {
            PhaseTelemetryCollector collector = plan.PhaseName == "phase2-rpm-response" ? phase2Telemetry : phase1Telemetry;
            activeCollector = collector;

            byte value = applying ? step.ProposedByte : step.OriginalByte;

            if (applying && step.StepIndex == 0)
                PersistRecoveryJournal(journalPath, signature, plan);

            string detail = "Pre-write safety checks failed.";
            bool preconditionsOk =
                step.TableOffset >= ZpcFanProbeTransaction.RecordSize &&
                step.TableOffset < ZpcFanTableCompiler.WritableStageBytes &&
                !OtherControllersRunning() &&
                wmi.BothFansReadBackAuto() &&
                (!applying || (SampleOnce(collector, "prewrite") && wmi.BothFansReadBackAuto())) &&
                ReadCoherent() is { } fresh &&
                fresh.WmiMode == plan.WmiMode &&
                fresh.Fanm == plan.Fanm &&
                fresh.VariantBit == plan.VariantBit &&
                (!applying || fresh.ActiveStage == plan.StageIndex) &&
                fresh.Snapshot132.AsSpan().SequenceEqual(expectedBefore132);

            bool success = preconditionsOk &&
                backend.TryWriteIteEcXramBytes(step.Address, [value], out detail, requiredChipId: ExpectedChipId);

            collector.Writes.Add(new
            {
                action = applying ? "apply" : "restore",
                plan.PhaseName,
                stepIndex = step.StepIndex,
                address = $"0x{step.Address:X4}",
                byteHex = $"{value:x2}",
                resultingCpuRpm = applying ? step.ResultingCpuRpm : (step.StepIndex == 0 ? plan.OriginalCpuRpm : plan.Steps[step.StepIndex - 1].ResultingCpuRpm),
                success,
                detail
            });

            if (!success)
                Fail($"EC write ({plan.PhaseName} {(applying ? "apply" : "restore")} step {step.StepIndex + 1}/{plan.Steps.Count}) at 0x{step.Address:X4} failed: {detail}");

            return success;
        }

        return ZpcFanProbeTransaction.RunTwoPhase(
            readCoherent: ReadCoherent,
            writeStep: WriteStep,
            sampleWhileSafe: p =>
            {
                bool isPhase2 = p.PhaseName == "phase2-rpm-response";
                PhaseTelemetryCollector collector = isPhase2 ? phase2Telemetry : phase1Telemetry;
                activeCollector = collector;
                return SampleWindow(collector, "modified", isPhase2 ? Phase2ModifiedDuration : Phase1ModifiedDuration, p);
            },
            evaluateRpmResponse: (p, completed) =>
            {
                bool isPhase2 = p.PhaseName == "phase2-rpm-response";
                PhaseTelemetryCollector collector = isPhase2 ? phase2Telemetry : phase1Telemetry;
                int threshold = isPhase2
                    ? ZpcFanProbeTransaction.ResponseProbeMeasurableRpmThreshold
                    : ZpcFanProbeTransaction.SmallProbeMeasurableRpmThreshold;
                return ZpcFanProbeTransaction.EvaluateRpmResponse(
                    collector.BaselineCpuRpms, collector.ModifiedCpuRpms, completed, collector.RestoredCpuRpms, threshold);
            },
            sampleAfterRestore: p =>
            {
                bool isPhase2 = p.PhaseName == "phase2-rpm-response";
                PhaseTelemetryCollector collector = isPhase2 ? phase2Telemetry : phase1Telemetry;
                activeCollector = collector;
                SampleWindow(collector, "restored", isPhase2 ? Phase2RestoredDuration : Phase1RestoredDuration, enforceSafety: false);
            },
            samplePrePhase2Baseline: () =>
            {
                activeCollector = phase2Telemetry;
                return SampleWindow(phase2Telemetry, "baseline", Phase2BaselineDuration);
            });
    }

    private static ZpcFanProbeTransaction.Result ExecuteRecovery(
        FanReferenceIdentity signature,
        string recoverFromJournalPath,
        PhaseTelemetryCollector collector,
        List<string> failures)
    {
        if (!ZpcFanReference.Matches(signature))
            return new(false, false, false, false, null, false, "Requires Predator PH16-73 with BIOS V1.53 and ZPC EC 1.05.");

        if (OtherControllersRunning())
            return new(false, false, false, false, null, false, "Another fan-control application is running (exit PreySense, PredatorSense, and NitroSense first).");

        using var wmi = new WmiController();
        PreySenseDriverBackend? backend = CpuDriverRuntime.Backend;
        if (backend is null)
            return new(false, false, false, false, null, false, CpuDriverRuntime.Status);

        using FileStream stream = File.OpenRead(recoverFromJournalPath);
        if (!TryParseJournal(stream, signature, out ZpcFanProbeTransaction.ProbePlan? journalPlan, out string parseError) ||
            journalPlan is null)
        {
            return new(false, false, false, false, null, false, parseError);
        }

        bool Fail(string reason)
        {
            failures.Add(reason);
            return false;
        }

        ZpcFanProbeTransaction.Snapshot? ReadCoherent()
        {
            if (!wmi.TryGetPowerProfileWmi(out byte wmiMode) || wmiMode != ZpcFanProbeTransaction.TurboWmiMode)
            {
                Fail($"Turbo mode did not verify (read 0x{wmiMode:X2}).");
                return null;
            }
            if (!backend.TryReadIteEcChipId(out ushort chipId, out _, out _) || chipId != ExpectedChipId)
            {
                Fail($"Expected ITE EC chip 0x{ExpectedChipId:X4} (read 0x{chipId:X4}).");
                return null;
            }
            if (!backend.TryReadIteEcXramByte(ZpcFanProbeTransaction.FanmAddress, out byte fanm, out string detail) ||
                fanm != ZpcFanProbeTransaction.TurboFanmSlot ||
                !backend.TryReadIteEcXramByte(ZpcFanProbeTransaction.VariantSelectorAddress, out byte variantByte, out detail) ||
                !backend.TryReadIteEcXramByte(ZpcFanProbeTransaction.FanStageAddress, out byte stage, out detail))
            {
                Fail(detail);
                return null;
            }

            var first = new byte[ZpcFanProbeTransaction.SnapshotSizeBytes];
            var second = new byte[ZpcFanProbeTransaction.SnapshotSizeBytes];
            if (!backend.TryReadIteEcXramBytes(ZpcFanProbeTransaction.TableBaseAddress, first, out detail) ||
                !backend.TryReadIteEcXramBytes(ZpcFanProbeTransaction.TableBaseAddress, second, out detail) ||
                !first.AsSpan().SequenceEqual(second))
            {
                Fail(detail);
                return null;
            }

            collector.Snapshots.Add(new { wmiMode = $"0x{wmiMode:X2}", fanm, variantBit = variantByte & 0x01, stage, snapshot132Hex = Convert.ToHexStringLower(first) });
            return new ZpcFanProbeTransaction.Snapshot(wmiMode, fanm, variantByte & 0x01, stage, first);
        }

        bool WriteRestoreStep(
            ZpcFanProbeTransaction.ProbePlan plan,
            ZpcFanProbeTransaction.ByteWriteStep step,
            byte[] expectedBefore132,
            bool applying)
        {
            if (applying)
                return false;

            string detail = "Pre-restore safety checks failed.";
            bool ok =
                step.TableOffset >= ZpcFanProbeTransaction.RecordSize &&
                step.TableOffset < ZpcFanTableCompiler.WritableStageBytes &&
                !OtherControllersRunning() &&
                wmi.BothFansReadBackAuto() &&
                ReadCoherent() is { } fresh &&
                fresh.WmiMode == plan.WmiMode &&
                fresh.Fanm == plan.Fanm &&
                fresh.VariantBit == plan.VariantBit &&
                fresh.Snapshot132.AsSpan().SequenceEqual(expectedBefore132) &&
                backend.TryWriteIteEcXramBytes(step.Address, [step.OriginalByte], out detail, requiredChipId: ExpectedChipId);

            collector.Writes.Add(new
            {
                action = "restore",
                plan.PhaseName,
                stepIndex = step.StepIndex,
                address = $"0x{step.Address:X4}",
                byteHex = $"{step.OriginalByte:x2}",
                success = ok,
                detail
            });
            return ok;
        }

        bool restored = ZpcFanProbeTransaction.Restore(ReadCoherent, WriteRestoreStep, journalPlan);
        return new(
            WriteAttempted: false,
            WriteVerified: false,
            MutationPersisted: false,
            SamplingCompleted: false,
            MeasurableRpmResponse: null,
            Restored: restored,
            Detail: restored
                ? "Factory 132-byte PH16-73 snapshot (121-byte table + 11 padding bytes) verified."
                : "Current 132-byte snapshot did not qualify for journal recovery or exact restoration did not verify.",
            Plan: journalPlan);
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
            BaselineHex: Convert.ToHexStringLower(plan.Baseline132),
            CreatedUtc: DateTime.UtcNow.ToString("O"),
            PhaseName: plan.PhaseName,
            OriginalBytesHex: Convert.ToHexStringLower(plan.OriginalBytes),
            ProposedBytesHex: Convert.ToHexStringLower(plan.ProposedBytes));

        using var stream = new FileStream(journalPath, FileMode.Create, FileAccess.Write, FileShare.None);
        JsonSerializer.Serialize(stream, journal, JsonOptions);
        stream.Flush(flushToDisk: true);
    }

    private static void WriteJsonReport(string reportPath, object payload)
    {
        using var reportStream = new FileStream(reportPath, FileMode.CreateNew, FileAccess.Write, FileShare.Read);
        using var writer = new StreamWriter(reportStream);
        writer.WriteLine(JsonSerializer.Serialize(payload, JsonOptions));
        writer.Flush();
    }

    private static void TryDeleteFile(string path)
    {
        try { File.Delete(path); }
        catch (IOException) { }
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
            foreach (var process in processes)
                process.Dispose();
        }
    }
}
