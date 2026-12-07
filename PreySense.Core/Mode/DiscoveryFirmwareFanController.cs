using PreySense.Core.Hardware;

namespace PreySense.Mode;

/// <summary>Owns only the 120 native table bytes of an identity- and factory-matched Discovery EC.</summary>
public sealed class DiscoveryFirmwareFanController
{
    internal sealed record Snapshot(byte Mode, byte Fanm, byte Slot, byte Stage, byte[] Bytes);
    private readonly object _gate = new();
    private readonly Func<Snapshot?> _read;
    private readonly Func<ushort, byte, Snapshot, bool> _write;
    private readonly Func<bool> _bothAuto;
    private Snapshot? _baseline;
    private byte[]? _expected;
    private byte[]? _uncertain;

    public DiscoveryFirmwareFanController(Func<PreySenseDriverBackend?> backend,
        Func<FanReferenceIdentity?> identity, ZpcFirmwareFanController.TryGetWmiMode getMode,
        Func<bool> bothAuto)
        : this(() => ReadHardware(backend(), identity(), getMode),
            (address, value, expected) =>
            {
                var device = backend();
                return device is { IsInitialized: true } && DiscoveryFanReference.Matches(identity()) &&
                    device.TryReadIteEcXramByte(DiscoveryFanReference.VariantSelectorAddress, out byte selector, out _) &&
                    DiscoveryFanReference.DecodeCoolingGroup(selector) == expected.Slot / 5 &&
                    device.TryReadIteEcXramByte(DiscoveryFanReference.FanmAddress, out byte fanm, out _) && fanm == expected.Fanm &&
                    device.TryReadIteEcXramByte(DiscoveryFanReference.LoadedSlotAddress, out byte slot, out _) && slot == expected.Slot &&
                    device.TryWriteIteEcXramBytes(address, [value], out _, requiredChipId: DiscoveryFanReference.ExpectedChipId);
            }, bothAuto)
    { }

    internal DiscoveryFirmwareFanController(Func<Snapshot?> read,
        Func<ushort, byte, Snapshot, bool> write, Func<bool> bothAuto)
    {
        _read = read;
        _write = write;
        _bothAuto = bothAuto;
    }

    public bool HasOwnedTable { get { lock (_gate) return _baseline is not null; } }

    public bool TryGetFactory(byte mode, out FactoryFanTable? table)
    {
        lock (_gate)
        {
            table = null;
            var current = _read();
            if (current is null || current.Mode != mode) return false;
            if (!IsFactory(current) && !IsOwned(current)) return false;
            table = DiscoveryFanReference.GetFactoryTable(mode, current.Slot / 5);
            return table is not null;
        }
    }

    public bool CheckOwnership()
    {
        lock (_gate)
            return _read() is { } current && IsOwned(current);
    }

    public bool TryApply(byte mode, ReadOnlySpan<byte> candidate, out string detail)
    {
        lock (_gate)
        {
            detail = "Discovery candidate or coherent Auto baseline is unavailable.";
            if (!DiscoveryFanReference.IsValidCandidate(candidate) || !_bothAuto() ||
                _read() is not { } current || current.Mode != mode)
                return false;
            if (IsFactory(current))
            {
                ClearOwnership();
                _baseline = current with { Bytes = current.Bytes.ToArray() };
                _expected = current.Bytes.ToArray();
            }
            else if (!IsOwned(current))
            {
                detail = "Discovery live table does not match factory or owned bytes.";
                return false;
            }
            var target = current.Bytes.ToArray();
            candidate.CopyTo(target);
            if (TryWriteTransition(current, target))
            {
                detail = "Discovery native EC table applied and read back.";
                return true;
            }
            bool restored = TryRestore(out _);
            detail = restored ? "Discovery write failed; factory restored." :
                "Discovery write failed; restoration is unverified.";
            return false;
        }
    }

    public bool TryRestore(out string detail)
    {
        lock (_gate)
        {
            detail = "Discovery native table ownership could not be resolved.";
            if (_baseline is null) { detail = "No owned Discovery table."; return true; }
            if (!_bothAuto() || _read() is not { } current) return false;
            if (IsFactory(current))
            {
                ClearOwnership();
                detail = "Discovery factory table is active.";
                return true;
            }
            if (!IsOwned(current) || !TryWriteTransition(current, _baseline.Bytes))
                return false;
            ClearOwnership();
            detail = "Discovery exact 132-byte restoration verified.";
            return true;
        }
    }

    private static bool IsFactory(Snapshot value) =>
        DiscoveryFanReference.MatchesFactory(value.Mode, value.Fanm, value.Slot, value.Bytes);

    private bool IsOwned(Snapshot value) =>
        _baseline is { } baseline && value.Mode == baseline.Mode && value.Fanm == baseline.Fanm &&
        value.Slot == baseline.Slot && value.Bytes.Length == DiscoveryFanReference.SnapshotSizeBytes &&
        ((_expected is not null && value.Bytes.AsSpan().SequenceEqual(_expected)) ||
         (_uncertain is not null && value.Bytes.AsSpan().SequenceEqual(_uncertain)));

    private void ClearOwnership() { _baseline = null; _expected = null; _uncertain = null; }

    private bool TryWriteTransition(Snapshot current, byte[] target)
    {
        const int length = DiscoveryFanReference.TableSizeBytes;
        if (target.Length != DiscoveryFanReference.SnapshotSizeBytes ||
            !target.AsSpan(length).SequenceEqual(current.Bytes.AsSpan(length))) return false;
        var writes = CompassFanTableCompiler.BuildTenByteRecordWriteOrder(
            current.Bytes.AsSpan(0, length), target.AsSpan(0, length),
            DiscoveryFanReference.StageCount, current.Stage);
        _expected = current.Bytes.ToArray();
        _uncertain = null;
        foreach (var (address, value) in writes)
        {
            _uncertain = _expected.ToArray();
            _uncertain[address - DiscoveryFanReference.TableBaseAddress] = value;
            if (!_write(address, value, current)) return false;
            _expected = _uncertain;
            _uncertain = null;
        }
        return _bothAuto() && _read() is { } after && after.Mode == current.Mode &&
            after.Fanm == current.Fanm && after.Slot == current.Slot &&
            after.Bytes.AsSpan().SequenceEqual(target);
    }

    private static Snapshot? ReadHardware(PreySenseDriverBackend? backend,
        FanReferenceIdentity? identity, ZpcFirmwareFanController.TryGetWmiMode getMode)
    {
        if (!DiscoveryFanReference.Matches(identity) || backend is not { IsInitialized: true } ||
            !backend.TryReadIteEcChipId(out ushort chip, out _, out _) || chip != DiscoveryFanReference.ExpectedChipId)
            return null;
        if (!ReadSelectors(out byte mode, out byte fanm, out byte slot, out byte stage)) return null;
        var first = new byte[DiscoveryFanReference.SnapshotSizeBytes];
        var second = new byte[first.Length];
        if (!backend.TryReadIteEcXramBytes(DiscoveryFanReference.TableBaseAddress, first, out _) ||
            !backend.TryReadIteEcXramBytes(DiscoveryFanReference.TableBaseAddress, second, out _) ||
            !first.AsSpan().SequenceEqual(second) ||
            !ReadSelectors(out byte modeAfter, out byte fanmAfter, out byte slotAfter, out byte stageAfter) ||
            mode != modeAfter || fanm != fanmAfter || slot != slotAfter || stage != stageAfter)
            return null;
        return new(mode, fanm, slot, stage, first);

        bool ReadSelectors(out byte modeValue, out byte fanmValue, out byte slotValue, out byte stageValue)
        {
            fanmValue = slotValue = stageValue = 0;
            return getMode(out modeValue) &&
                backend.TryReadIteEcXramByte(DiscoveryFanReference.VariantSelectorAddress, out byte selectorValue, out _) &&
                backend.TryReadIteEcXramByte(DiscoveryFanReference.FanmAddress, out fanmValue, out _) &&
                backend.TryReadIteEcXramByte(DiscoveryFanReference.LoadedSlotAddress, out slotValue, out _) &&
                backend.TryReadIteEcXramByte(DiscoveryFanReference.StageAddress, out stageValue, out _) &&
                slotValue < 20 &&
                DiscoveryFanReference.DecodeCoolingGroup(selectorValue) == slotValue / 5 &&
                slotValue % 5 == fanmValue &&
                DiscoveryFanReference.SlotForMode(modeValue) == fanmValue && stageValue < DiscoveryFanReference.StageCount;
        }
    }
}
