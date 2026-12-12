using PreySense.Core.Hardware;

namespace PreySense.Mode;

/// <summary>Owns ZPC-layout table changes with a coherent factory baseline and both fans in OEM Auto.</summary>
public sealed class ZpcFirmwareFanController
{
    public delegate bool TryGetWmiMode(out byte mode);

    private readonly object _gate = new();
    private readonly Func<ZpcFanProbeTransaction.Snapshot?> _read;
    private readonly Func<ushort, byte, bool> _write;
    private readonly Func<bool> _readBothFansAuto;
    private readonly Func<bool>? _isAcPowered;
    private readonly Func<ZpcFanProbeTransaction.Snapshot, bool>? _checkSoftwareOwnership;
    private readonly Func<ZpcFanProbeTransaction.RpmTableByteStep, ZpcFanProbeTransaction.Snapshot, bool>? _writeSoftwareTarget;
    private ZpcFanProbeTransaction.RpmTablePlan? _ownedPlan;
    private ZpcFanProbeTransaction.Snapshot? _ownedBaseline;
    private int _attemptedSteps;
    private ZpcFanProbeTransaction.RpmTablePlan? _pendingReplacement;
    private int _attemptedReplacementSteps;

    public ZpcFirmwareFanController(
        Func<PreySenseDriverBackend?> getBackend, Func<FanReferenceIdentity?> getIdentity,
        TryGetWmiMode tryGetMode, Func<bool> readBothFansAuto, Func<bool>? isAcPowered = null)
        : this(
            () => ReadHardware(getBackend(), getIdentity(), tryGetMode),
            (address, value) => getBackend()?.TryWriteIteEcXramBytes(
                address, [value], out _, requiredChipId: 0x5570) == true,
            readBothFansAuto,
            expected => CheckSoftwareOwnership(getBackend(), expected),
            (step, expected) => WriteSoftwareTarget(getBackend(), step, expected),
            isAcPowered)
    {
    }

    internal ZpcFirmwareFanController(
        Func<ZpcFanProbeTransaction.Snapshot?> read,
        Func<ushort, byte, bool> write, Func<bool> readBothFansAuto,
        Func<ZpcFanProbeTransaction.Snapshot, bool>? checkSoftwareOwnership = null,
        Func<ZpcFanProbeTransaction.RpmTableByteStep, ZpcFanProbeTransaction.Snapshot, bool>? writeSoftwareTarget = null,
        Func<bool>? isAcPowered = null)
    {
        _read = read;
        _write = write;
        _readBothFansAuto = readBothFansAuto;
        _checkSoftwareOwnership = checkSoftwareOwnership;
        _writeSoftwareTarget = writeSoftwareTarget;
        _isAcPowered = isAcPowered;
    }

    public bool HasOwnedTable
    {
        get { lock (_gate) return _ownedPlan is not null; }
    }

    public bool CheckSoftwareTableOwnership()
    {
        lock (_gate)
        {
            if (_ownedPlan is not { } plan || _ownedBaseline is not { } baseline || _pendingReplacement is not null)
                return false;
            return _checkSoftwareOwnership is not null && baseline.Snapshot132[2] > 0
                ? _checkSoftwareOwnership(baseline)
                : plan.MatchState(_read()) == plan.StepCount;
        }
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

    internal FactoryFanTable? ReadLiveFactory(byte wmiMode, bool forEditing)
    {
        lock (_gate)
        {
            var snapshot = _read();
            if (snapshot?.WmiMode != wmiMode ||
                (forEditing && snapshot.IsZpd && _isAcPowered?.Invoke() != true))
                return null;
            return MatchFactory(snapshot);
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

            if (baseline.IsZpd && _isAcPowered?.Invoke() != true)
            {
                detail = "ZPD fan edits require AC power.";
                return false;
            }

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
                    if (_writeSoftwareTarget is not null && IsSoftwareRpmReplacement(baseline, current, replacement))
                    {
                        replaced = ApplySoftwareReplacement(replacement, current);
                    }
                    else
                    {
                        replaced = ZpcFanProbeTransaction.ApplyRpmTable(replacement, _read, (step, expected) =>
                        {
                            if (!MatchesBeforeWrite(expected))
                                return false;
                            _attemptedReplacementSteps++;
                            return _write(step.Address, step.After);
                        });
                    }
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

    private static bool IsSoftwareRpmReplacement(ZpcFanProbeTransaction.Snapshot factory,
        ZpcFanProbeTransaction.Snapshot current, ZpcFanProbeTransaction.RpmTablePlan replacement)
    {
        if (factory.Snapshot132[2] == 0 || current.Snapshot132[2] != 0)
            return false;

        for (int i = 0; i < replacement.StepCount; i++)
        {
            int offset = replacement.GetWrite(i).Address - ZpcFanProbeTransaction.TableBaseAddress;
            if (offset < ZpcFanReference.RecordSize || offset % ZpcFanReference.RecordSize is < 6 or > 9)
                return false;
        }

        return true;
    }

    private bool ApplySoftwareReplacement(ZpcFanProbeTransaction.RpmTablePlan replacement,
        ZpcFanProbeTransaction.Snapshot initial)
    {
        // Both WMI controls and the complete coherent table are verified at the transaction
        // boundary. Per byte, check the hardware selectors, Auto state and the lead-in
        // witness that a factory reload resets, then compare and verify the actual byte.
        for (int i = 0; i < replacement.StepCount; i++)
        {
            _attemptedReplacementSteps++;
            if (!_writeSoftwareTarget!(replacement.GetWrite(i), initial))
                return false;
        }

        return _readBothFansAuto() && replacement.MatchState(_read()) == replacement.StepCount;
    }

    private static bool CheckSoftwareOwnership(PreySenseDriverBackend? backend, ZpcFanProbeTransaction.Snapshot expected) =>
        backend is not null &&
        backend.TryReadIteEcXramByteFast(ZpcFanProbeTransaction.FanmAddress, out byte fanm) && fanm == expected.Fanm &&
        backend.TryReadIteEcXramByteFast(ZpcFanReference.VariantSelectorAddress, out byte variant) &&
        (variant & 1) == expected.VariantBit &&
        backend.TryReadIteEcXramByteFast(0x0564, out byte custom) && (custom & 0x30) == 0 &&
        backend.TryReadIteEcXramByteFast(0x0563, out byte fullPwm) && (fullPwm & 0x10) == 0 &&
        backend.TryReadIteEcXramByteFast(ZpcFanProbeTransaction.TableBaseAddress + 2, out byte leadInRise) && leadInRise == 0;

    private static bool WriteSoftwareTarget(PreySenseDriverBackend? backend,
        ZpcFanProbeTransaction.RpmTableByteStep step, ZpcFanProbeTransaction.Snapshot expected) =>
        backend?.TryCompareWriteIteEcXramByte(step.Address, step.Before, step.After, 0x5570,
            () => CheckSoftwareOwnership(backend, expected)) == true;

    private bool MatchesBeforeWrite(ZpcFanProbeTransaction.Snapshot expected)
    {
        if (!_readBothFansAuto() || _read() is not { } current)
            return false;

        return current.IsZpd == expected.IsZpd && current.WmiMode == expected.WmiMode && current.Fanm == expected.Fanm &&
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

    private static bool IsFactorySnapshot(ZpcFanProbeTransaction.Snapshot snapshot) => MatchFactory(snapshot) is not null;

    private static FactoryFanTable? MatchFactory(ZpcFanProbeTransaction.Snapshot snapshot) =>
        ZpcFanReference.TryMatchFactoryCapture(snapshot.WmiMode, snapshot.Fanm, snapshot.VariantBit,
            snapshot.Snapshot132, snapshot.Snapshot132, out var factory, zpd: snapshot.IsZpd) ? factory : null;

    private static ZpcFanProbeTransaction.Snapshot? ReadHardware(PreySenseDriverBackend? backend,
        FanReferenceIdentity? identity, TryGetWmiMode tryGetMode)
    {
        bool zpd = ZpdFanReference.Matches(identity);
        if (backend is null || !backend.IsInitialized || (!zpd && !ZpcFanReference.Matches(identity)) ||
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

        return new(mode, fanm, variant, 0, first) { IsZpd = zpd };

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
