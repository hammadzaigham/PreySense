using System.Threading;
using PreySense.Core.Hardware;

namespace PreySense.Mode;

public sealed record CompassFanSnapshot(byte WmiMode, byte FanmSlot, int CpuStage, byte[] Table132);

public sealed record CompassFanTransactionResult(
    bool Success,
    bool WriteAccepted,
    bool ReadbackVerified,
    bool Restored,
    string Detail,
    byte[]? BaselineSnapshot132 = null);

/// <summary>
/// Capability-gated native EC XRAM (0x0800..0x086D, 132-byte coherent snapshot) fan-table
/// controller for verified Predator PHN16-71 (ITE IT5570, ZGRJ EC 1.05) firmware family.
/// </summary>
public static class CompassFanController
{
    private static readonly Lock HardwareGate = new();

    private static bool _hasOwnedTable;
    private static byte? _ownedWmiMode;
    private static byte[]? _ownedTable110;
    private static byte[]? _ownedBaselineSnapshot132;

    public static bool HasOwnedTable
    {
        get { lock (HardwareGate) return _hasOwnedTable; }
    }

    public static byte? OwnedWmiMode
    {
        get { lock (HardwareGate) return _ownedWmiMode; }
    }

    public static void ResetOwnership()
    {
        lock (HardwareGate)
        {
            _hasOwnedTable = false;
            _ownedWmiMode = null;
            _ownedTable110 = null;
            _ownedBaselineSnapshot132 = null;
        }
    }

    public static bool IsSupportedHardware(PreySenseDriverBackend? backend, FanReferenceIdentity? identity, out string detail)
    {
        if (!CompassFanReference.Matches(identity))
        {
            detail = "Native ZGRJ fan table requires Predator PHN16-71 with verified ZGRJ EC firmware (1.05).";
            return false;
        }
        if (backend is null || !backend.IsInitialized)
        {
            detail = "PreySenseDriver is not initialized.";
            return false;
        }
        if (!backend.TryReadIteEcChipId(out ushort chipId, out _, out _) || chipId != CompassFanReference.ExpectedChipId)
        {
            detail = $"Expected ITE IT5570 (0x{CompassFanReference.ExpectedChipId:X4}), found 0x{chipId:X4}.";
            return false;
        }

        lock (HardwareGate)
        {
            if (!TryReadStateUnsafe(backend, out byte fanm, out byte cpuStage, out detail))
                return false;
            if (!CompassFanReference.TryModeFromFanmSlot(fanm, out _))
            {
                detail = $"Unexpected ZGRJ FANM slot 0x{fanm:X2}.";
                return false;
            }
            if (cpuStage >= CompassFanReference.StageCount)
            {
                detail = $"Unexpected ZGRJ CPU stage {cpuStage}.";
                return false;
            }

            var probe = new byte[CompassFanReference.SnapshotSizeBytes];
            if (!backend.TryReadIteEcXramBytes(CompassFanReference.TableBaseAddress, probe, out detail))
                return false;
            if (!CompassFanReference.TryDecodeSnapshot(probe, out _, out string? decodeError))
            {
                detail = $"Live EC table failed ZGRJ validation: {decodeError}";
                return false;
            }
        }

        detail = "Verified PHN16-71 IT5570 ZGRJ EC firmware family.";
        return true;
    }

    public static bool TryReadCoherentSnapshot(
        PreySenseDriverBackend? backend,
        byte expectedWmiMode,
        out CompassFanSnapshot? snapshot,
        out string detail)
    {
        snapshot = null;
        if (backend is null || !backend.IsInitialized)
        {
            detail = "PreySenseDriver is not initialized.";
            return false;
        }

        lock (HardwareGate)
        {
            return TryReadCoherentSnapshotUnsafe(backend, expectedWmiMode, out snapshot, out detail);
        }
    }

    public static bool TryApplyTable(
        PreySenseDriverBackend? backend,
        FanReferenceIdentity? identity,
        byte expectedWmiMode,
        ReadOnlySpan<byte> table110,
        out CompassFanTransactionResult result)
    {
        if (!ValidateCandidateBytes(table110, out string? validationError))
        {
            result = new(false, false, false, false, validationError ?? "Invalid ZGRJ fan table.");
            return false;
        }

        if (!IsSupportedHardware(backend, identity, out string hwDetail))
        {
            result = new(false, false, false, false, hwDetail);
            return false;
        }

        byte[] target110 = table110.ToArray();
        lock (HardwareGate)
        {
            result = ApplyTransactionUnsafe(
                expectedWmiMode,
                target110,
                () => TryReadCoherentSnapshotUnsafe(backend!, expectedWmiMode, out var snap, out _) ? snap : null,
                (addr, val) => backend!.TryWriteIteEcXramBytes(addr, [val], out _, requiredChipId: CompassFanReference.ExpectedChipId));

            if (result.Success)
            {
                _hasOwnedTable = true;
                _ownedWmiMode = expectedWmiMode;
                _ownedTable110 = target110;
                _ownedBaselineSnapshot132 ??= result.BaselineSnapshot132;
            }
            else if (result.Restored)
            {
                _hasOwnedTable = false;
                _ownedWmiMode = null;
                _ownedTable110 = null;
            }
            else if (result.BaselineSnapshot132 is not null)
            {
                // Preserve baseline snapshot for recovery if restoration failed.
                _ownedBaselineSnapshot132 ??= result.BaselineSnapshot132;
            }

            return result.Success;
        }
    }

    public static bool TryRestoreFactoryTable(
        PreySenseDriverBackend? backend,
        FanReferenceIdentity? identity,
        byte expectedWmiMode,
        out CompassFanTransactionResult result)
    {
        if (!CompassFanReference.TryFanmSlotForMode(expectedWmiMode, out _))
        {
            result = new(false, false, false, false, $"Unsupported WMI mode 0x{expectedWmiMode:X2}.");
            return false;
        }

        if (!IsSupportedHardware(backend, identity, out string hwDetail))
        {
            result = new(false, false, false, false, hwDetail);
            return false;
        }

        var factoryStages = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(expectedWmiMode)];
        byte[] factory110 = CompassFanTableCompiler.Compile(factoryStages);

        lock (HardwareGate)
        {
            result = ApplyTransactionUnsafe(
                expectedWmiMode,
                factory110,
                () => TryReadCoherentSnapshotUnsafe(backend!, expectedWmiMode, out var snap, out _) ? snap : null,
                (addr, val) => backend!.TryWriteIteEcXramBytes(addr, [val], out _, requiredChipId: CompassFanReference.ExpectedChipId));

            if (result.Success)
            {
                _hasOwnedTable = false;
                _ownedWmiMode = null;
                _ownedTable110 = null;
                _ownedBaselineSnapshot132 = null;
            }
            return result.Success;
        }
    }

    public static bool TryRestoreSnapshot(
        PreySenseDriverBackend? backend,
        FanReferenceIdentity? identity,
        byte expectedWmiMode,
        ReadOnlySpan<byte> baselineSnapshot132,
        out CompassFanTransactionResult result)
    {
        if (!CompassFanReference.TryDecodeSnapshot(baselineSnapshot132, out var stages, out string? decodeError) ||
            !CompassFanTableCompiler.ValidateCandidateStages(stages, out decodeError))
        {
            result = new(false, false, false, false, decodeError ?? "Invalid baseline snapshot.");
            return false;
        }

        if (!IsSupportedHardware(backend, identity, out string hwDetail))
        {
            result = new(false, false, false, false, hwDetail);
            return false;
        }

        byte[] baseline = baselineSnapshot132.ToArray();
        lock (HardwareGate)
        {
            result = RestoreTransactionUnsafe(
                expectedWmiMode,
                baseline,
                () => TryReadCoherentSnapshotUnsafe(backend!, expectedWmiMode, out var snap, out _) ? snap : null,
                (addr, val) => backend!.TryWriteIteEcXramBytes(addr, [val], out _, requiredChipId: CompassFanReference.ExpectedChipId));

            if (result.Restored)
            {
                _hasOwnedTable = false;
                _ownedWmiMode = null;
                _ownedTable110 = null;
                _ownedBaselineSnapshot132 = null;
            }
            return result.Restored;
        }
    }

    /// <summary>
    /// Transport-abstracted transaction for deterministic unit testing and serialized execution:
    /// captures coherent pre-write snapshot, preserves 22 trailing bytes, validates candidate,
    /// writes in safe multi-byte order, verifies coherent readback, detects mode conflicts, and
    /// performs exact restoration on failure.
    /// </summary>
    public static CompassFanTransactionResult ApplyTransaction(
        byte expectedWmiMode,
        ReadOnlySpan<byte> targetTable110,
        Func<CompassFanSnapshot?> readCoherent,
        Func<ushort, byte, bool> writeByte)
    {
        if (!ValidateCandidateBytes(targetTable110, out string? validationError))
            return new(false, false, false, false, validationError ?? "Invalid ZGRJ fan table.");

        return ApplyTransactionUnsafe(expectedWmiMode, targetTable110.ToArray(), readCoherent, writeByte);
    }

    private static CompassFanTransactionResult ApplyTransactionUnsafe(
        byte expectedWmiMode,
        byte[] targetTable110,
        Func<CompassFanSnapshot?> readCoherent,
        Func<ushort, byte, bool> writeByte)
    {
        if (!CompassFanReference.TryFanmSlotForMode(expectedWmiMode, out byte expectedSlot))
            return new(false, false, false, false, $"Unsupported WMI mode 0x{expectedWmiMode:X2}.");

        CompassFanSnapshot? initial = readCoherent();
        if (initial is null || initial.WmiMode != expectedWmiMode || initial.FanmSlot != expectedSlot ||
            initial.Table132.Length != CompassFanReference.SnapshotSizeBytes ||
            !CompassFanReference.TryDecodeSnapshot(initial.Table132, out _, out _))
        {
            return new(false, false, false, false, "Could not capture a coherent ZGRJ baseline snapshot before write.");
        }

        byte[] baseline132 = initial.Table132.ToArray();
        byte[] expected132 = CompassFanTableCompiler.ApplyToSnapshot(baseline132, targetTable110);

        if (baseline132.AsSpan().SequenceEqual(expected132))
            return new(true, true, true, false, "Target ZGRJ fan table is already active.", baseline132);

        var writePlan = CompassFanTableCompiler.BuildSafeWriteOrder(
            baseline132.AsSpan(0, CompassFanReference.TableSizeBytes),
            targetTable110,
            initial.CpuStage);

        bool allWritesAccepted = true;
        foreach (var (address, value) in writePlan)
        {
            if (!writeByte(address, value))
            {
                allWritesAccepted = false;
                break;
            }
        }

        if (!allWritesAccepted)
        {
            var rollback = RestoreTransactionUnsafe(expectedWmiMode, baseline132, readCoherent, writeByte);
            return new(false, false, false, rollback.Restored,
                $"EC fan-table write failed; rollback {(rollback.Restored ? "verified" : "FAILED")}.",
                baseline132);
        }

        CompassFanSnapshot? after = readCoherent();
        if (after is null || after.WmiMode != expectedWmiMode || after.FanmSlot != expectedSlot)
        {
            var rollback = RestoreTransactionUnsafe(expectedWmiMode, baseline132, readCoherent, writeByte);
            return new(false, true, false, rollback.Restored,
                $"Mode or FANM changed during write; rollback {(rollback.Restored ? "verified" : "FAILED")}.",
                baseline132);
        }

        if (!after.Table132.AsSpan().SequenceEqual(expected132))
        {
            var rollback = RestoreTransactionUnsafe(expectedWmiMode, baseline132, readCoherent, writeByte);
            return new(false, true, false, rollback.Restored,
                $"Coherent 132-byte EC fan-table readback verification failed; rollback {(rollback.Restored ? "verified" : "FAILED")}.",
                baseline132);
        }

        return new(true, true, true, false, "ZGRJ native EC fan table applied and verified.", baseline132);
    }

    private static CompassFanTransactionResult RestoreTransactionUnsafe(
        byte expectedWmiMode,
        byte[] baselineSnapshot132,
        Func<CompassFanSnapshot?> readCoherent,
        Func<ushort, byte, bool> writeByte)
    {
        if (!CompassFanReference.TryFanmSlotForMode(expectedWmiMode, out byte expectedSlot))
            return new(false, false, false, false, $"Unsupported WMI mode 0x{expectedWmiMode:X2}.");

        CompassFanSnapshot? current = readCoherent();
        if (current is null || current.WmiMode != expectedWmiMode || current.FanmSlot != expectedSlot)
            return new(false, false, false, false, "Mode changed before restoration; skipped restore to avoid cross-mode corruption.", baselineSnapshot132);

        if (current.Table132.AsSpan().SequenceEqual(baselineSnapshot132))
            return new(true, true, true, true, "ZGRJ baseline snapshot already active.", baselineSnapshot132);

        if (!current.Table132.AsSpan(CompassFanReference.TableSizeBytes).SequenceEqual(
                baselineSnapshot132.AsSpan(CompassFanReference.TableSizeBytes)))
        {
            return new(false, false, false, false, "Protected trailing 22 bytes changed unexpectedly; skipped restore.", baselineSnapshot132);
        }

        var restorePlan = CompassFanTableCompiler.BuildSafeWriteOrder(
            current.Table132.AsSpan(0, CompassFanReference.TableSizeBytes),
            baselineSnapshot132.AsSpan(0, CompassFanReference.TableSizeBytes),
            current.CpuStage);

        bool allAccepted = true;
        foreach (var (address, value) in restorePlan)
        {
            if (!writeByte(address, value))
            {
                allAccepted = false;
                break;
            }
        }

        CompassFanSnapshot? verified = readCoherent();
        bool restored = allAccepted && verified is not null &&
                        verified.WmiMode == expectedWmiMode && verified.FanmSlot == expectedSlot &&
                        verified.Table132.AsSpan().SequenceEqual(baselineSnapshot132);

        return new(restored, allAccepted, restored, restored,
            restored ? "ZGRJ exact restoration verified." : "ZGRJ exact restoration failed verification.",
            baselineSnapshot132);
    }

    private static bool ValidateCandidateBytes(ReadOnlySpan<byte> table110, out string? error)
    {
        if (!CompassFanReference.TryDecodeTable(table110, out var stages, out error))
            return false;
        return CompassFanTableCompiler.ValidateCandidateStages(stages, out error);
    }

    private static bool TryReadStateUnsafe(PreySenseDriverBackend backend, out byte fanmSlot, out byte cpuStage, out string detail)
    {
        fanmSlot = 0;
        cpuStage = 0;
        if (!backend.TryReadIteEcXramByte(CompassFanReference.FanmAddress, out fanmSlot, out detail))
            return false;
        return backend.TryReadIteEcXramByte(CompassFanReference.CpuStageAddress, out cpuStage, out detail);
    }

    private static bool TryReadCoherentSnapshotUnsafe(
        PreySenseDriverBackend backend,
        byte expectedWmiMode,
        out CompassFanSnapshot? snapshot,
        out string detail)
    {
        snapshot = null;
        if (!CompassFanReference.TryFanmSlotForMode(expectedWmiMode, out byte expectedSlot))
        {
            detail = $"Unsupported WMI mode 0x{expectedWmiMode:X2}.";
            return false;
        }

        if (!TryReadStateUnsafe(backend, out byte fanmBefore, out byte stageBefore, out detail))
            return false;
        if (fanmBefore != expectedSlot)
        {
            detail = $"FANM slot mismatch (expected 0x{expectedSlot:X2} for mode 0x{expectedWmiMode:X2}, read 0x{fanmBefore:X2}).";
            return false;
        }
        if (stageBefore >= CompassFanReference.StageCount)
        {
            detail = $"Invalid ZGRJ CPU stage {stageBefore}.";
            return false;
        }

        var first = new byte[CompassFanReference.SnapshotSizeBytes];
        var second = new byte[CompassFanReference.SnapshotSizeBytes];
        if (!backend.TryReadIteEcXramBytes(CompassFanReference.TableBaseAddress, first, out detail) ||
            !backend.TryReadIteEcXramBytes(CompassFanReference.TableBaseAddress, second, out detail))
            return false;

        if (!TryReadStateUnsafe(backend, out byte fanmAfter, out byte stageAfter, out detail))
            return false;
        if (fanmAfter != fanmBefore || stageAfter != stageBefore || !first.AsSpan().SequenceEqual(second))
        {
            detail = $"EC snapshot changed during read (FANM 0x{fanmBefore:X2}->0x{fanmAfter:X2}, CPU stage {stageBefore}->{stageAfter}).";
            return false;
        }

        if (!CompassFanReference.TryDecodeSnapshot(first, out _, out string? decodeError))
        {
            detail = $"Invalid ZGRJ snapshot: {decodeError}";
            return false;
        }

        snapshot = new CompassFanSnapshot(expectedWmiMode, fanmBefore, stageBefore, first);
        detail = "Coherent ZGRJ snapshot captured.";
        return true;
    }
}
