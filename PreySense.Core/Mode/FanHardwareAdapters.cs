using System;
using System.Linq;
using PreySense.Core.Hardware;

namespace PreySense.Mode;

/// <summary>
/// Thin adapter for Neo16S (ZBJ-KQ EC 1.08) and Macan (Macan_ARX EC 1.08) coupled 12x11 fan tables.
/// </summary>
public sealed class Neo16SMacanFanAdapter : IFanHardwareAdapter
{
    private readonly Func<PreySenseDriverBackend?> _getBackend;
    private readonly Func<FanReferenceIdentity?> _getIdentity;
    private readonly Func<(bool ok, byte mode)> _tryGetPowerMode;

    public Neo16SMacanFanAdapter(
        FanFamilyId family,
        Func<PreySenseDriverBackend?> getBackend,
        Func<FanReferenceIdentity?> getIdentity,
        Func<(bool ok, byte mode)> tryGetPowerMode)
    {
        if (family is not (FanFamilyId.Neo16S or FanFamilyId.Macan))
            throw new ArgumentOutOfRangeException(nameof(family), family, "Expected Neo16S or Macan.");
        Family = family;
        _getBackend = getBackend;
        _getIdentity = getIdentity;
        _tryGetPowerMode = tryGetPowerMode;
    }

    public FanFamilyId Family { get; }
    public bool HasOwnedTable => NativeEcFanTableController.HasOwnedTable;
    public bool RequiresResumeOwnershipProof => true;

    public bool TryApplyTable(byte wmiMode, ReadOnlySpan<byte> table132, out string detail)
    {
        byte? expectedFanm = wmiMode switch { 5 => (byte)0, 4 => (byte)1, 1 => (byte)2, 0 => (byte)3, 6 => (byte)4, _ => null };
        if (expectedFanm is not byte fanm)
        {
            detail = $"Unsupported WMI mode 0x{wmiMode:X2} for native EC fan table.";
            return false;
        }

        return NativeEcFanTableController.TryApplyNativeTable(
            _getBackend(),
            _getIdentity(),
            fanm,
            table132,
            out detail);
    }

    public bool TryRestoreFactoryTable(byte wmiMode, int variantBit, out string detail) =>
        NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(
            _getBackend(),
            _getIdentity(),
            variantBit,
            out detail);

    public bool TryVerifyFactoryTable(byte wmiMode, int variantBit, out string detail) =>
        NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(
            _getBackend(),
            _getIdentity(),
            variantBit,
            out detail,
            allowWrite: false);

    public bool TryReadLiveFactoryTable(byte wmiMode, int variantBit, out FactoryFanTable? table, out string? sourceDetail) =>
        TryReadLiveTable(wmiMode, variantBit, allowCustomTerminalCeiling: false, out table, out sourceDetail);

    private bool TryReadLiveTable(byte wmiMode, int variantBit, bool allowCustomTerminalCeiling, out FactoryFanTable? table, out string? sourceDetail)
    {
        table = null;
        sourceDetail = null;
        var backend = _getBackend();
        if (backend is null || !backend.IsInitialized)
            return false;

        int? expectedEcMode = wmiMode switch { 5 => 0, 4 => 1, 1 => 2, 0 => 3, 6 => 4, _ => null };
        if (expectedEcMode is null)
            return false;

        byte[] first = new byte[132];
        byte[] second = new byte[132];
        for (int attempt = 0; attempt < 3; attempt++)
        {
            var (okBefore, modeBefore) = _tryGetPowerMode();
            if (!okBefore || modeBefore != wmiMode)
            {
                sourceDetail = $"WMI mode mismatch before read (requested=0x{wmiMode:X2}).";
                return false;
            }
            if (!backend.TryReadIteEcXramByte(0x0554, out byte ecModeBefore, out string ecDetail) || ecModeBefore != expectedEcMode.Value)
            {
                sourceDetail = $"EC FANM mismatch before read (expected={expectedEcMode.Value}, actual={ecModeBefore}; {ecDetail}).";
                return false;
            }

            if (!backend.TryReadIteEcXramBytes(0x0800, first, out string d1) ||
                !backend.TryReadIteEcXramBytes(0x0800, second, out _))
            {
                sourceDetail = d1;
                return false;
            }

            var (okAfter, modeAfter) = _tryGetPowerMode();
            if (!okAfter || modeAfter != wmiMode ||
                !backend.TryReadIteEcXramByte(0x0554, out byte ecModeAfter, out _) || ecModeAfter != expectedEcMode.Value)
                continue;

            if (first.AsSpan().SequenceEqual(second))
            {
                if (FactoryFanReference.TryDecodeLiveXramTable(first, wmiMode, variantBit, out table, out string? decodeError, allowCustomTerminalCeiling))
                {
                    sourceDetail = $"{d1} FANM={ecModeAfter} XRAM[0x0800..0x0883]";
                    return true;
                }
                sourceDetail = decodeError;
                return false;
            }
        }

        sourceDetail = "EC XRAM[0x0800..0x0883] did not stabilize for the requested mode.";
        return false;
    }

    public bool TryEncodeFirmwareProfile(FanCurveProfile profile, FactoryFanTable factory, out byte[] bytes, out string? error) =>
        NativeEcFanTableController.TryEncodeNativeStages(
            profile.NativeStages,
            factory,
            out bytes,
            out error,
            profile.NativeCustomCpuCeilingRpm,
            profile.NativeCustomGpuCeilingRpm);

    public bool VerifyOwnedTableAfterResume(byte wmiMode, int variantBit, ReadOnlySpan<byte> expectedOwnedTable132) =>
        TryReadLiveTable(wmiMode, variantBit, allowCustomTerminalCeiling: true, out var table, out _) &&
        table is { Layout: var layout } &&
        (layout == NativeFanTableLayout.Neo16S || layout == NativeFanTableLayout.Macan) &&
        NativeEcFanTableController.EncodeFactoryTable(table).AsSpan().SequenceEqual(expectedOwnedTable132);
}

/// <summary>
/// Thin adapter for Compass (PHN16-71 ZGRJ EC 1.05) 11x10 fan tables.
/// </summary>
public sealed class CompassFanAdapter : IFanHardwareAdapter
{
    private readonly Func<PreySenseDriverBackend?> _getBackend;
    private readonly Func<FanReferenceIdentity?> _getIdentity;
    private readonly Func<(bool ok, byte mode)> _tryGetPowerMode;

    public CompassFanAdapter(
        Func<PreySenseDriverBackend?> getBackend,
        Func<FanReferenceIdentity?> getIdentity,
        Func<(bool ok, byte mode)> tryGetPowerMode)
    {
        _getBackend = getBackend;
        _getIdentity = getIdentity;
        _tryGetPowerMode = tryGetPowerMode;
    }

    public FanFamilyId Family => FanFamilyId.Compass;
    public bool HasOwnedTable => CompassFanController.HasOwnedTable;
    public bool RequiresResumeOwnershipProof => false;

    public bool TryApplyTable(byte wmiMode, ReadOnlySpan<byte> table132, out string detail)
    {
        bool ok = CompassFanController.TryApplyTable(_getBackend(), _getIdentity(), wmiMode, table132, out var result);
        detail = result.Detail;
        return ok;
    }

    public bool TryRestoreFactoryTable(byte wmiMode, int variantBit, out string detail)
    {
        bool ok = CompassFanController.TryRestoreFactoryTable(_getBackend(), _getIdentity(), wmiMode, out var result);
        detail = result.Detail;
        return ok;
    }

    public bool TryVerifyFactoryTable(byte wmiMode, int variantBit, out string detail)
    {
        detail = "Could not confirm the current Compass fan mode.";
        var (ok, mode) = _tryGetPowerMode();
        var backend = _getBackend();
        if (!ok ||
            !CompassFanController.IsSupportedHardware(backend, _getIdentity(), out detail) ||
            !CompassFanController.TryReadCoherentSnapshot(backend!, mode, out var current, out detail))
            return false;

        byte[] expected = CompassFanTableCompiler.Compile(CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(mode)]);
        bool matched = current is not null && current.Table132.AsSpan(0, expected.Length).SequenceEqual(expected);
        detail = matched ? "Compass factory table verified." : "Compass factory table did not match.";
        return matched;
    }

    public bool TryReadLiveFactoryTable(byte wmiMode, int variantBit, out FactoryFanTable? table, out string? sourceDetail)
    {
        table = null;
        var backend = _getBackend();
        if (backend is null || !backend.IsInitialized)
        {
            sourceDetail = null;
            return false;
        }
        if (!CompassFanController.TryReadCoherentSnapshot(backend, wmiMode, out var snap, out sourceDetail) || snap is null)
            return false;
        if (!CompassFanReference.TryDecodeSnapshot(snap.Table132, out var decoded, out string? decodeError))
        {
            sourceDetail = decodeError;
            return false;
        }
        table = FactoryFanReference.CreateCompassTable(wmiMode, decoded);
        sourceDetail = "Direct EC XRAM 0x0800..0x086D (ZGRJ)";
        return true;
    }

    public bool TryEncodeFirmwareProfile(FanCurveProfile profile, FactoryFanTable factory, out byte[] bytes, out string? error) =>
        CompassFanTableCompiler.TryCompileFromNativeStages(profile.NativeStages, out bytes, out error);

    public bool VerifyOwnedTableAfterResume(byte wmiMode, int variantBit, ReadOnlySpan<byte> expectedOwnedTable132) => false;
}

/// <summary>
/// Thin adapter for ZPC / Emira (PH16-73 ZPC EC 1.05) 11x11 fan tables, preserving Turbo-only & restoration gates.
/// </summary>
public sealed class ZpcFanAdapter : IFanHardwareAdapter
{
    private readonly ZpcFirmwareFanController _controller;
    private readonly Func<PreySenseDriverBackend?> _getBackend;
    private readonly Func<(bool ok, byte mode)> _tryGetPowerMode;

    public ZpcFanAdapter(
        ZpcFirmwareFanController controller,
        Func<PreySenseDriverBackend?> getBackend,
        Func<(bool ok, byte mode)> tryGetPowerMode)
    {
        _controller = controller;
        _getBackend = getBackend;
        _tryGetPowerMode = tryGetPowerMode;
    }

    public FanFamilyId Family => FanFamilyId.Zpc;
    public bool HasOwnedTable => _controller.HasOwnedTable;
    public bool RequiresResumeOwnershipProof => false;

    public bool TryApplyTable(byte wmiMode, ReadOnlySpan<byte> table132, out string detail) =>
        _controller.TryApply(wmiMode, table132.ToArray(), out detail);

    public bool TryRestoreFactoryTable(byte wmiMode, int variantBit, out string detail) =>
        _controller.TryRestore(out detail);

    public bool TryVerifyFactoryTable(byte wmiMode, int variantBit, out string detail) =>
        NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(
            _getBackend(), null, variantBit, out detail, allowWrite: false);

    public bool TryReadLiveFactoryTable(byte wmiMode, int variantBit, out FactoryFanTable? table, out string? sourceDetail)
    {
        table = null;
        sourceDetail = null;
        var backend = _getBackend();
        if (backend is null || !backend.IsInitialized)
            return false;

        if (!backend.TryReadIteEcChipId(out ushort chipId, out _, out _) || chipId != 0x5570)
        {
            sourceDetail = "ZPC factory preview requires ITE 0x5570.";
            return false;
        }

        byte[] first = new byte[ZpcFanReference.SnapshotSizeBytes];
        byte[] second = new byte[ZpcFanReference.SnapshotSizeBytes];
        if (!ReadSelectors(out byte fanm, out int variant) ||
            !backend.TryReadIteEcXramBytes(ZpcFanProbeTransaction.TableBaseAddress, first, out _) ||
            !backend.TryReadIteEcXramBytes(ZpcFanProbeTransaction.TableBaseAddress, second, out _) ||
            !ReadSelectors(out byte fanmAfter, out int variantAfter) ||
            fanm != fanmAfter || variant != variantAfter ||
            !ZpcFanReference.TryMatchFactoryCapture(wmiMode, fanm, variant, first, second, out table))
        {
            sourceDetail = $"ZPC EC snapshot did not match a stable factory table for WMI mode 0x{wmiMode:X2}.";
            return false;
        }

        sourceDetail = $"Direct EC XRAM 0x0800..0x0883 (ZPC FANM {fanm}, variant {variant}).";
        return true;

        bool ReadSelectors(out byte selector, out int variantBitOut)
        {
            selector = 0;
            variantBitOut = 0;
            var (ok, observedMode) = _tryGetPowerMode();
            if (!ok || observedMode != wmiMode ||
                !backend.TryReadIteEcXramByte(ZpcFanProbeTransaction.FanmAddress, out selector, out _) ||
                !backend.TryReadIteEcXramByte(ZpcFanReference.VariantSelectorAddress, out byte raw, out _))
                return false;

            variantBitOut = raw & 1;
            return true;
        }
    }

    public bool TryEncodeFirmwareProfile(FanCurveProfile profile, FactoryFanTable factory, out byte[] bytes, out string? error)
    {
        var reference = ZpcFanReference.GetFactoryTable((byte)factory.EcModeCode, factory.VariantBit);
        var baseline = new ZpcFanProbeTransaction.Snapshot(factory.WmiMode, (byte)factory.EcModeCode,
            factory.VariantBit, 0, ZpcFanTableCompiler.EncodeTable(reference, padToSnapshot132: true));
        var stages = profile.NativeStages ?? FanCurveProfile.CreateDefaultNativeStages(factory);
        if (stages.Count < ZpcFanTableCompiler.WritableStageCount)
        {
            bytes = [];
            error = "ZPC Firmware requires all normal stages.";
            return false;
        }

        return ZpcFanTableCompiler.TryCompileStages(
            stages.Take(ZpcFanTableCompiler.WritableStageCount).ToArray(), reference,
            out bytes, out error, padToSnapshot132: true) &&
            ZpcFanProbeTransaction.TryPlanFirmwareTable(baseline, bytes, out _, out error);
    }

    public bool VerifyOwnedTableAfterResume(byte wmiMode, int variantBit, ReadOnlySpan<byte> expectedOwnedTable132) => false;
}

/// <summary>
/// Thin adapter for Discovery (PH16-71 ZGRB-E EC 1.06) 12x10 fan tables, preserving all unverified write/restoration gates.
/// </summary>
public sealed class DiscoveryFanAdapter : IFanHardwareAdapter
{
    private readonly DiscoveryFirmwareFanController _controller;
    private readonly Func<(bool ok, byte mode)> _tryGetPowerMode;
    private readonly Action? _onFactoryQualified;

    public DiscoveryFanAdapter(
        DiscoveryFirmwareFanController controller,
        Func<(bool ok, byte mode)> tryGetPowerMode,
        Action? onFactoryQualified = null)
    {
        _controller = controller;
        _tryGetPowerMode = tryGetPowerMode;
        _onFactoryQualified = onFactoryQualified;
    }

    public FanFamilyId Family => FanFamilyId.Discovery;
    public bool HasOwnedTable => _controller.HasOwnedTable;
    public bool RequiresResumeOwnershipProof => false;

    public bool TryApplyTable(byte wmiMode, ReadOnlySpan<byte> table132, out string detail) =>
        _controller.TryApply(wmiMode, table132, out detail);

    public bool TryRestoreFactoryTable(byte wmiMode, int variantBit, out string detail) =>
        _controller.TryRestore(out detail);

    public bool TryVerifyFactoryTable(byte wmiMode, int variantBit, out string detail)
    {
        var (okMode, discoveryMode) = _tryGetPowerMode();
        bool ok = !_controller.HasOwnedTable && okMode && _controller.TryGetFactory(discoveryMode, out _);
        detail = ok ? "Discovery factory table verified." : "Discovery factory table unverified.";
        return ok;
    }

    public bool TryReadLiveFactoryTable(byte wmiMode, int variantBit, out FactoryFanTable? table, out string? sourceDetail)
    {
        bool ok = _controller.TryGetFactory(wmiMode, out table);
        if (ok)
            _onFactoryQualified?.Invoke();
        sourceDetail = ok ? "Coherent Discovery native factory/owned table." : "Discovery native table did not qualify.";
        return ok;
    }

    public bool TryEncodeFirmwareProfile(FanCurveProfile profile, FactoryFanTable factory, out byte[] bytes, out string? error) =>
        DiscoveryFanReference.TryCompile(profile.NativeStages ?? FanCurveProfile.CreateDefaultNativeStages(factory), out bytes, out error);

    public bool VerifyOwnedTableAfterResume(byte wmiMode, int variantBit, ReadOnlySpan<byte> expectedOwnedTable132) => false;
}
