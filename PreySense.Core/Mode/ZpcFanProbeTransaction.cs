using System;
using System.Linq;

namespace PreySense.Mode;

/// <summary>
/// Pure, offline-testable bounded single-byte probe planner and self-restoring state machine
/// for Predator PH16-73 (Emira_ARX, ZPC EC 1.05, ITE 0x5570) Turbo (FANM = 0) 11×11 fan tables.
/// </summary>
public static class ZpcFanProbeTransaction
{
    public const ushort TableBaseAddress = 0x0800;
    public const int TableSizeBytes = ZpcFanReference.TableSizeBytes; // 121
    public const int SnapshotSizeBytes = ZpcFanReference.SnapshotSizeBytes; // 132
    public const int RecordSize = ZpcFanReference.RecordSize; // 11
    public const int StageCount = ZpcFanReference.StageCount; // 11
    public const int TerminalStageIndex = StageCount - 1; // 10 (protected 6000/6100 RPM ceiling)
    public const int CpuTargetRpmLowByteOffset = 7; // big-endian u16 at record[6..7]

    public const ushort VariantSelectorAddress = ZpcFanReference.VariantSelectorAddress; // 0x054E
    public const ushort FanmAddress = 0x0554;
    public const ushort FanStageAddress = 0x0555;

    public const byte TurboWmiMode = 0x05;
    public const byte TurboFanmSlot = 0;
    public const int ProbeDeltaRpm = 50;
    public const int MaxSafeTemperatureCelsius = 90;

    /// <summary>Coherent EC snapshot for a ZPC 121-byte fan table and selector state.</summary>
    public sealed record Snapshot(byte WmiMode, byte Fanm, int VariantBit, int ActiveStage, byte[] Table121);

    /// <summary>Verified single-byte low-byte CPU RPM probe plan for a non-terminal Turbo stage.</summary>
    public sealed record ProbePlan(
        byte WmiMode,
        byte Fanm,
        int VariantBit,
        int StageIndex,
        ushort Address,
        int TableOffset,
        byte OriginalByte,
        byte ProposedByte,
        int OriginalCpuRpm,
        int ProposedCpuRpm,
        int NextStageCpuRpm,
        byte[] Baseline121,
        byte[] Expected121);

    /// <summary>Outcome of executing a bounded ZPC probe transaction.</summary>
    public sealed record Result(
        bool WriteVerified,
        bool SamplingCompleted,
        bool Restored,
        string Detail,
        ProbePlan? Plan = null);

    /// <summary>
    /// Validates that temperatures are strictly below the 90 °C safety ceiling.
    /// CPU temperature must be present and valid; GPU temperature may be absent when the dGPU is asleep.
    /// </summary>
    public static bool IsThermalSafe(int? cpuTempC, int? gpuTempC)
    {
        if (cpuTempC is null or <= 0 or >= MaxSafeTemperatureCelsius)
            return false;
        if (gpuTempC is not null && gpuTempC is <= 0 or >= MaxSafeTemperatureCelsius)
            return false;
        return true;
    }

    /// <summary>
    /// Plans a bounded single-byte (+50 RPM low-byte-only) CPU target probe for the active non-terminal
    /// stage in PH16-73 Turbo (FANM = 0), verifying exact 121-byte factory baseline match for variant 0 or 1
    /// and guaranteeing Stage 10 terminal ceiling invariance.
    /// </summary>
    public static bool TryPlanTurboCpuProbe(
        ReadOnlySpan<byte> tableBytes,
        byte wmiMode,
        byte fanm,
        int variantBit,
        int activeStage,
        out ProbePlan? plan,
        out string failureReason)
    {
        plan = null;
        failureReason = string.Empty;

        if (!ZpcFanReference.TryGetVerifiedFanmForWmiMode(wmiMode, out byte expectedFanm) ||
            wmiMode != TurboWmiMode ||
            fanm != expectedFanm)
        {
            failureReason = $"Requires verified Turbo mode (WMI 0x{TurboWmiMode:X2}, FANM {TurboFanmSlot}); observed WMI 0x{wmiMode:X2}, FANM {fanm}.";
            return false;
        }

        if (variantBit is < 0 or > 1)
        {
            failureReason = $"Invalid ZPC variant selector bit {variantBit} (expected 0 or 1 from XRAM 0x{VariantSelectorAddress:X4}).";
            return false;
        }

        if (!TryExtractTable121(tableBytes, out ReadOnlySpan<byte> table121, out failureReason))
            return false;

        ZpcFanTable factoryTable = ZpcFanReference.GetFactoryTable(fanm, variantBit);
        byte[] baseline121 = ZpcFanTableCompiler.EncodeTable(factoryTable, padToSnapshot132: false);
        if (!table121.SequenceEqual(baseline121))
        {
            failureReason = $"Current 121-byte EC table does not match the exact PH16-73 Turbo factory baseline (variant {variantBit}).";
            return false;
        }

        if (activeStage <= 0 || activeStage >= TerminalStageIndex)
        {
            failureReason = $"Active stage {activeStage} is not a probe-eligible non-terminal cooling stage (requires Stage 1..{TerminalStageIndex - 1}; Stage 0 lead-in and Stage {TerminalStageIndex} ceiling are protected).";
            return false;
        }

        FactoryFanStage stage = factoryTable.Stages[activeStage];
        FactoryFanStage nextStage = factoryTable.Stages[activeStage + 1];
        if (stage.CpuTargetRpm <= 0)
        {
            failureReason = $"Active stage {activeStage} has non-positive CPU target RPM ({stage.CpuTargetRpm}).";
            return false;
        }

        int proposedRpm = stage.CpuTargetRpm + ProbeDeltaRpm;
        if (proposedRpm > ushort.MaxValue || (proposedRpm >> 8) != (stage.CpuTargetRpm >> 8))
        {
            failureReason = $"Stage {activeStage} (+{ProbeDeltaRpm} RPM from {stage.CpuTargetRpm} to {proposedRpm}) would cross a high-byte boundary and cannot be probed with a single byte.";
            return false;
        }

        if (proposedRpm >= nextStage.CpuTargetRpm || proposedRpm >= factoryTable.CpuCustomCeilingRpm)
        {
            failureReason = $"Stage {activeStage} proposed target ({proposedRpm} RPM) is not strictly below Stage {activeStage + 1} ({nextStage.CpuTargetRpm} RPM) and terminal ceiling ({factoryTable.CpuCustomCeilingRpm} RPM).";
            return false;
        }

        int tableOffset = activeStage * RecordSize + CpuTargetRpmLowByteOffset;
        if (tableOffset < RecordSize || tableOffset >= ZpcFanTableCompiler.WritableStageBytes)
        {
            failureReason = $"Computed probe offset 0x{tableOffset:X2} falls outside protected non-terminal writable bounds.";
            return false;
        }

        byte originalByte = baseline121[tableOffset];
        byte proposedByte = (byte)(proposedRpm & 0xFF);
        if (originalByte == proposedByte)
        {
            failureReason = "Proposed probe byte equals the original baseline byte.";
            return false;
        }

        byte[] expected121 = baseline121.ToArray();
        expected121[tableOffset] = proposedByte;

        // Explicitly guarantee Stage 10 terminal ceiling (bytes 110..120) is untouched and table validates cleanly.
        int stage10Offset = TerminalStageIndex * RecordSize;
        string? validationError = null;
        if (!expected121.AsSpan(stage10Offset, RecordSize).SequenceEqual(baseline121.AsSpan(stage10Offset, RecordSize)) ||
            !ZpcFanTableCompiler.TryValidateCompiledTable(expected121, factoryTable, out validationError))
        {
            failureReason = $"Planned mutation failed ZPC table invariants: {validationError ?? "Stage 10 mismatch."}";
            return false;
        }

        plan = new ProbePlan(
            WmiMode: wmiMode,
            Fanm: fanm,
            VariantBit: variantBit,
            StageIndex: activeStage,
            Address: (ushort)(TableBaseAddress + tableOffset),
            TableOffset: tableOffset,
            OriginalByte: originalByte,
            ProposedByte: proposedByte,
            OriginalCpuRpm: stage.CpuTargetRpm,
            ProposedCpuRpm: proposedRpm,
            NextStageCpuRpm: nextStage.CpuTargetRpm,
            Baseline121: baseline121,
            Expected121: expected121);
        return true;
    }

    /// <summary>
    /// Runs the bounded single-byte write, readback verification, sampling window, and guaranteed exact 121-byte restore.
    /// </summary>
    public static Result Run(
        Func<Snapshot?> readCoherent,
        Func<ProbePlan, bool> writeProposed,
        Func<ProbePlan, bool> writeRestore,
        Func<ProbePlan, bool> sampleWhileSafe)
    {
        ArgumentNullException.ThrowIfNull(readCoherent);
        ArgumentNullException.ThrowIfNull(writeProposed);
        ArgumentNullException.ThrowIfNull(writeRestore);
        ArgumentNullException.ThrowIfNull(sampleWhileSafe);

        Snapshot? initial = readCoherent();
        if (initial is null)
            return new Result(false, false, false, "Could not capture a coherent initial 121-byte EC snapshot.");

        if (!TryPlanTurboCpuProbe(
                initial.Table121,
                initial.WmiMode,
                initial.Fanm,
                initial.VariantBit,
                initial.ActiveStage,
                out ProbePlan? plan,
                out string planError) ||
            plan is null)
        {
            return new Result(false, false, false, planError);
        }

        Snapshot? preflight = readCoherent();
        if (!MatchesPlanTable(preflight, plan, plan.Baseline121) || preflight!.ActiveStage != plan.StageIndex)
            return new Result(false, false, false, "Mode, variant, active stage, or 121-byte table changed before the write.", plan);

        bool writeVerified = false;
        bool samplingCompleted = false;
        bool restored = false;
        string detail;

        try
        {
            bool wrote = writeProposed(plan);
            Snapshot? afterWrite = wrote ? readCoherent() : null;
            writeVerified = wrote && MatchesPlanTable(afterWrite, plan, plan.Expected121);

            if (writeVerified)
            {
                bool sampled = sampleWhileSafe(plan);
                Snapshot? afterSample = sampled ? readCoherent() : null;
                samplingCompleted = sampled && MatchesPlanTable(afterSample, plan, plan.Expected121);
                detail = samplingCompleted
                    ? "Single-byte write verified and sampling completed."
                    : "Sampling aborted before completion.";
            }
            else
            {
                detail = "Single-byte write or readback verification failed.";
            }
        }
        catch (Exception ex)
        {
            detail = $"Probe interrupted: {ex.Message}";
        }
        finally
        {
            try
            {
                restored = Restore(readCoherent, writeRestore, plan);
            }
            catch (Exception)
            {
                restored = false;
            }
        }

        return new Result(
            writeVerified,
            samplingCompleted,
            restored,
            restored ? detail : $"{detail} Exact 121-byte restoration could not be verified.",
            plan);
    }

    /// <summary>
    /// Verifies the 121-byte table is already at factory baseline or reverts the exact single-byte probe mutation
    /// and confirms exact 121-byte readback. Refuses to overwrite an unrecognized table state.
    /// </summary>
    public static bool Restore(
        Func<Snapshot?> readCoherent,
        Func<ProbePlan, bool> writeRestore,
        ProbePlan plan)
    {
        ArgumentNullException.ThrowIfNull(readCoherent);
        ArgumentNullException.ThrowIfNull(writeRestore);
        ArgumentNullException.ThrowIfNull(plan);

        Snapshot? current = readCoherent();
        if (current is null ||
            current.WmiMode != plan.WmiMode ||
            current.Fanm != plan.Fanm ||
            current.VariantBit != plan.VariantBit)
        {
            return false;
        }

        if (current.Table121.AsSpan().SequenceEqual(plan.Baseline121))
            return true;

        if (!current.Table121.AsSpan().SequenceEqual(plan.Expected121))
            return false;

        if (!writeRestore(plan))
            return false;

        Snapshot? after = readCoherent();
        return MatchesPlanTable(after, plan, plan.Baseline121);
    }

    private static bool MatchesPlanTable(Snapshot? snapshot, ProbePlan plan, byte[] expectedTable121) =>
        snapshot is not null &&
        snapshot.WmiMode == plan.WmiMode &&
        snapshot.Fanm == plan.Fanm &&
        snapshot.VariantBit == plan.VariantBit &&
        snapshot.Table121.Length == TableSizeBytes &&
        snapshot.Table121.AsSpan().SequenceEqual(expectedTable121);

    private static bool TryExtractTable121(
        ReadOnlySpan<byte> source,
        out ReadOnlySpan<byte> table121,
        out string failureReason)
    {
        if (source.Length == TableSizeBytes)
        {
            table121 = source;
            failureReason = string.Empty;
            return true;
        }

        if (source.Length == SnapshotSizeBytes && source[TableSizeBytes..].IndexOfAnyExcept((byte)0) < 0)
        {
            table121 = source[..TableSizeBytes];
            failureReason = string.Empty;
            return true;
        }

        table121 = default;
        failureReason = $"Expected {TableSizeBytes}-byte ZPC table (or {SnapshotSizeBytes}-byte zero-padded snapshot), got {source.Length} bytes.";
        return false;
    }
}
