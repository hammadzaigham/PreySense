using System;

namespace PreySense.Mode;

/// <summary>
/// Shared fan-control transaction and lifecycle coordinator.
/// Owns serialized locking, native-table ownership tracking, resume ownership proof,
/// shutdown restoration, and Auto-handoff recovery across all EC fan families.
/// </summary>
public sealed class FanControlCoordinator
{
    private readonly object _gate = new();
    private byte _ownedMode = 0xFF;
    private byte[]? _ownedTable132;
    private bool _nativeEcTableApplied;
    private bool _resumeRequiresOwnershipProof;

    public object Gate => _gate;

    public bool IsNativeEcTableApplied
    {
        get { lock (_gate) return _nativeEcTableApplied; }
    }

    public byte OwnedMode
    {
        get { lock (_gate) return _ownedMode; }
    }

    public bool ResumeRequiresOwnershipProof
    {
        get { lock (_gate) return _resumeRequiresOwnershipProof; }
    }

    public bool HasAnyOwnedTable(IFanHardwareAdapter? adapter = null)
    {
        lock (_gate)
            return _nativeEcTableApplied || adapter?.HasOwnedTable == true;
    }

    public bool TryApplyNativeTable(
        IFanHardwareAdapter adapter,
        byte wmiMode,
        ReadOnlySpan<byte> table132,
        out string detail)
    {
        ArgumentNullException.ThrowIfNull(adapter);
        lock (_gate)
        {
            if (!adapter.TryApplyTable(wmiMode, table132, out detail))
                return false;

            _nativeEcTableApplied = true;
            _ownedMode = wmiMode;
            _ownedTable132 = table132.ToArray();
            _resumeRequiresOwnershipProof = false;
            return true;
        }
    }

    public bool TryRestoreFactoryTableIfOwned(
        IFanHardwareAdapter adapter,
        byte wmiMode,
        int variantBit,
        out string detail)
    {
        ArgumentNullException.ThrowIfNull(adapter);
        lock (_gate)
        {
            if (!_nativeEcTableApplied && !adapter.HasOwnedTable)
            {
                detail = string.Empty;
                return true;
            }

            if (_resumeRequiresOwnershipProof && !HasResumeOwnershipProofUnsafe(adapter, wmiMode, variantBit))
            {
                detail = "Resume fan ownership proof failed; skipping factory table write.";
                return false;
            }

            if (!adapter.TryRestoreFactoryTable(wmiMode, variantBit, out detail))
                return false;

            ClearOwnedStateUnsafe();
            return true;
        }
    }

    public bool ReconcileAfterResume(
        IFanHardwareAdapter? adapter,
        byte activeMode,
        int variantBit,
        Func<bool> restoreAutoMode,
        out string detail)
    {
        ArgumentNullException.ThrowIfNull(restoreAutoMode);
        lock (_gate)
        {
            if (!_nativeEcTableApplied && adapter?.HasOwnedTable != true)
            {
                detail = string.Empty;
                return true;
            }

            if (adapter is null)
            {
                detail = "No fan hardware adapter available for resume reconciliation.";
                return false;
            }

            _resumeRequiresOwnershipProof = _nativeEcTableApplied && adapter.RequiresResumeOwnershipProof;
            byte targetMode = _ownedMode != 0xFF ? _ownedMode : activeMode;

            bool tableOk = true;
            detail = string.Empty;
            if (targetMode != 0xFF)
                tableOk = TryRestoreFactoryTableIfOwned(adapter, targetMode, variantBit, out detail);

            bool autoOk = restoreAutoMode();
            if (!tableOk)
                return false;
            if (!autoOk)
            {
                detail = "OEM Auto fan mode could not be confirmed after resume.";
                return false;
            }

            return true;
        }
    }

    public bool RestoreOnShutdown(
        IFanHardwareAdapter? adapter,
        Func<(bool ok, byte mode)> tryGetPowerMode,
        int variantBit,
        Func<bool> restoreAutoMode,
        out string detail)
    {
        ArgumentNullException.ThrowIfNull(tryGetPowerMode);
        ArgumentNullException.ThrowIfNull(restoreAutoMode);
        lock (_gate)
        {
            detail = string.Empty;
            bool tableOk = true;
            if ((_nativeEcTableApplied || adapter?.HasOwnedTable == true) && adapter is not null)
            {
                var (ok, mode) = tryGetPowerMode();
                byte targetMode = ok ? mode : _ownedMode;
                if (targetMode != 0xFF)
                    tableOk = TryRestoreFactoryTableIfOwned(adapter, targetMode, variantBit, out detail);
                else
                {
                    tableOk = false;
                    detail = "Active mode could not be read on shutdown.";
                }
            }

            bool autoOk = restoreAutoMode();
            return tableOk && autoOk;
        }
    }

    public bool HasResumeOwnershipProof(IFanHardwareAdapter adapter, byte wmiMode, int variantBit)
    {
        ArgumentNullException.ThrowIfNull(adapter);
        lock (_gate)
            return HasResumeOwnershipProofUnsafe(adapter, wmiMode, variantBit);
    }

    public void ClearOwnedState()
    {
        lock (_gate)
            ClearOwnedStateUnsafe();
    }

    private bool HasResumeOwnershipProofUnsafe(IFanHardwareAdapter adapter, byte wmiMode, int variantBit)
    {
        if (adapter.TryVerifyFactoryTable(wmiMode, variantBit, out _))
            return true;

        return _ownedTable132 is { } owned &&
            adapter.VerifyOwnedTableAfterResume(wmiMode, variantBit, owned);
    }

    private void ClearOwnedStateUnsafe()
    {
        _nativeEcTableApplied = false;
        _ownedMode = 0xFF;
        _ownedTable132 = null;
        _resumeRequiresOwnershipProof = false;
    }
}
