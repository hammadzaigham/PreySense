using PreySense.Core.Hardware;

namespace PreySense.Mode;

/// <summary>Owns ZPC table changes to a coherent factory table with both fans in OEM Auto.</summary>
public sealed class ZpcFirmwareFanController
{
    public delegate bool TryGetWmiMode(out byte mode);

    private readonly object _gate = new();
    private readonly Func<ZpcFanProbeTransaction.Snapshot?> _read;
    private readonly Func<ushort, byte, bool> _write;
    private readonly Func<bool> _readBothFansAuto;
    private ZpcFanProbeTransaction.RpmTablePlan? _ownedPlan;
    private ZpcFanProbeTransaction.Snapshot? _ownedBaseline;
    private int _attemptedSteps;
    private ZpcFanProbeTransaction.RpmTablePlan? _pendingReplacement;
    private int _attemptedReplacementSteps;

    public ZpcFirmwareFanController(
        Func<PreySenseDriverBackend?> getBackend, Func<FanReferenceIdentity?> getIdentity,
        TryGetWmiMode tryGetMode, Func<bool> readBothFansAuto)
        : this(
            () => ReadHardware(getBackend(), getIdentity(), tryGetMode),
            (address, value) => getBackend()?.TryWriteIteEcXramBytes(
                address, [value], out _, requiredChipId: 0x5570) == true,
            readBothFansAuto)
    {
    }

    internal ZpcFirmwareFanController(
        Func<ZpcFanProbeTransaction.Snapshot?> read,
        Func<ushort, byte, bool> write, Func<bool> readBothFansAuto)
    {
        _read = read;
        _write = write;
        _readBothFansAuto = readBothFansAuto;
    }

    public bool HasOwnedTable
    {
        get { lock (_gate) return _ownedPlan is not null; }
    }

    public bool TryReadFactoryBaseline(byte wmiMode, out ZpcFanProbeTransaction.Snapshot? baseline, out string detail)
    {
        lock (_gate)
        {
            var current = _read();
            int ownedState = _ownedPlan?.MatchState(current) ?? -1;
            baseline = ownedState >= 0 && ownedState <= _attemptedSteps
                ? _ownedBaseline
                : current;
            if (baseline?.WmiMode == wmiMode && IsFactorySnapshot(baseline))
            {
                detail = "Coherent, factory-matched ZPC table.";
                return true;
            }

            baseline = null;
            detail = "The current ZPC mode did not present a coherent factory table.";
            return false;
        }
    }

    public bool TryApply(byte wmiMode, byte[] candidate132, out string detail)
    {
        lock (_gate)
        {
            if (!_readBothFansAuto())
            {
                detail = "ZPC fan edits require both fans in OEM Auto.";
                return false;
            }

            if (_pendingReplacement is not null && !TryRestoreUnsafe(out detail))
                return false;

            // Validate the replacement against the remembered factory image before releasing a good table.
            if (!TryReadFactoryBaseline(wmiMode, out var baseline, out detail) || baseline is null)
                return false;

            if (candidate132.AsSpan().SequenceEqual(baseline.Snapshot132))
                return TryRestoreUnsafe(out detail);

            if (!ZpcFanProbeTransaction.TryPlanFirmwareTable(baseline, candidate132, out var plan, out string? planDetail) ||
                plan is null)
            {
                detail = planDetail ?? "ZPC fan changes did not satisfy the table write constraints.";
                return false;
            }

            var current = _read();
            if (_ownedPlan is { } previous && current is not null &&
                previous.MatchState(current) == previous.StepCount && _attemptedSteps == previous.StepCount)
            {
                if (plan.MatchState(current) == plan.StepCount)
                {
                    detail = "ZPC fan table already matches the requested targets.";
                    return true;
                }

                if (!ZpcFanProbeTransaction.TryPlanFirmwareTransition(baseline, current.Snapshot132, candidate132,
                        out var replacement, out string? replacementDetail) || replacement is null)
                {
                    detail = replacementDetail ?? "Could not plan the owned ZPC table replacement.";
                    return false;
                }

                _pendingReplacement = replacement;
                _attemptedReplacementSteps = 0;
                bool replaced = false;
                try
                {
                    replaced = ZpcFanProbeTransaction.ApplyRpmTable(replacement, _read, (step, expected) =>
                    {
                        if (!MatchesBeforeWrite(expected))
                            return false;
                        _attemptedReplacementSteps++;
                        return _write(step.Address, step.After);
                    });
                    if (replaced)
                    {
                        _ownedPlan = plan;
                        _attemptedSteps = plan.StepCount;
                        _pendingReplacement = null;
                    }
                }
                finally
                {
                    if (!replaced)
                        TryRestoreUnsafe(out _);
                }

                detail = replaced ? "ZPC fan targets updated and verified." : "ZPC fan target replacement failed.";
                return replaced;
            }

            if (!TryRestoreUnsafe(out detail))
                return false;

            _ownedBaseline = baseline;
            _ownedPlan = plan;
            _attemptedSteps = 0;
            bool applied = false;
            try
            {
                applied = ZpcFanProbeTransaction.ApplyRpmTable(plan, _read, (step, expected) =>
                {
                    if (!MatchesBeforeWrite(expected))
                        return false;
                    _attemptedSteps++;
                    return _write(step.Address, step.After);
                });
            }
            finally
            {
                if (!applied)
                    TryRestoreUnsafe(out _);
            }

            detail = applied
                ? "ZPC fan table applied and verified."
                : _ownedPlan is not null
                    ? "ZPC fan apply failed. Ownership retained for recovery."
                    : "ZPC fan apply failed; no pending table mutation remains.";
            return applied;
        }
    }

    public bool TryRestore(out string detail)
    {
        lock (_gate)
            return TryRestoreUnsafe(out detail);
    }

    private bool TryRestoreUnsafe(out string detail)
    {
        if (_ownedPlan is not { } plan || _attemptedSteps == 0)
        {
            ClearOwnership();
            detail = "No ZPC fan table mutation to restore.";
            return true;
        }

        var current = _read();
        if (current is not null && IsFactorySnapshot(current))
        {
            ClearOwnership();
            detail = "ZPC already presents an exact factory table.";
            return true;
        }

        if (_pendingReplacement is { } replacement)
        {
            if (!ZpcFanProbeTransaction.RestoreRpmTable(replacement, _read, (step, expected) =>
                    MatchesBeforeWrite(expected) && _write(step.Address, step.Before), _attemptedReplacementSteps))
            {
                detail = "ZPC replacement rollback could not verify table ownership.";
                return false;
            }

            _pendingReplacement = null;
            _attemptedReplacementSteps = 0;
        }

        bool restored = ZpcFanProbeTransaction.RestoreRpmTable(plan, ReadOwnedState, (step, expected) =>
            MatchesBeforeWrite(expected) && _write(step.Address, step.Before));
        if (restored)
            ClearOwnership();

        detail = restored
            ? "ZPC factory table restored and verified."
            : "ZPC restoration refused or failed. Current state could not be verified for safe recovery.";
        return restored;

        ZpcFanProbeTransaction.Snapshot? ReadOwnedState()
        {
            var snapshot = _read();
            int state = plan.MatchState(snapshot);
            return state >= 0 && state <= _attemptedSteps ? snapshot : null;
        }
    }

    private bool MatchesBeforeWrite(ZpcFanProbeTransaction.Snapshot expected)
    {
        if (!_readBothFansAuto() || _read() is not { } current)
            return false;

        return current.WmiMode == expected.WmiMode && current.Fanm == expected.Fanm &&
            current.VariantBit == expected.VariantBit &&
            current.Snapshot132.AsSpan().SequenceEqual(expected.Snapshot132);
    }

    private void ClearOwnership()
    {
        _ownedPlan = null;
        _pendingReplacement = null;
        _attemptedReplacementSteps = 0;
        _ownedBaseline = null;
        _attemptedSteps = 0;
    }

    private static bool IsFactorySnapshot(ZpcFanProbeTransaction.Snapshot snapshot) =>
        ZpcFanReference.TryMatchFactoryCapture(snapshot.WmiMode, snapshot.Fanm, snapshot.VariantBit,
            snapshot.Snapshot132, snapshot.Snapshot132, out _);

    private static ZpcFanProbeTransaction.Snapshot? ReadHardware(PreySenseDriverBackend? backend,
        FanReferenceIdentity? identity, TryGetWmiMode tryGetMode)
    {
        if (backend is null || !backend.IsInitialized || !ZpcFanReference.Matches(identity) ||
            !backend.TryReadIteEcChipId(out ushort chipId, out _, out _) || chipId != 0x5570)
            return null;

        byte[] first = new byte[ZpcFanProbeTransaction.SnapshotSizeBytes];
        byte[] second = new byte[first.Length];
        if (!ReadSelectors(out byte mode, out byte fanm, out int variant) ||
            !backend.TryReadIteEcXramBytes(ZpcFanProbeTransaction.TableBaseAddress, first, out _) ||
            !backend.TryReadIteEcXramBytes(ZpcFanProbeTransaction.TableBaseAddress, second, out _) ||
            !ReadSelectors(out byte modeAfter, out byte fanmAfter, out int variantAfter) ||
            modeAfter != mode || fanmAfter != fanm || variantAfter != variant ||
            !first.AsSpan().SequenceEqual(second))
            return null;

        return new(mode, fanm, variant, 0, first);

        bool ReadSelectors(out byte wmiMode, out byte selector, out int variantBit)
        {
            selector = 0;
            variantBit = 0;
            if (!tryGetMode(out wmiMode) ||
                !backend.TryReadIteEcXramByte(ZpcFanProbeTransaction.FanmAddress, out selector, out _) ||
                !backend.TryReadIteEcXramByte(ZpcFanReference.VariantSelectorAddress, out byte raw, out _))
                return false;

            variantBit = raw & 1;
            return true;
        }
    }
}
