using PreySense.Core.Hardware;

namespace PreySense.Mode;

/// <summary>ZGWB-E owns its table. Only the two applied headroom requests are writable here.</summary>
public sealed class EtronFanAdapter(
    Func<PreySenseDriverBackend?> backendProvider,
    IDirectEcFanBoostWmiAdapter wmi,
    ZpcFirmwareFanController.TryGetWmiMode getMode) : IFanHardwareAdapter
{
    private readonly object _gate = new();
    private volatile PreySenseDriverBackend? _qualified;
    private int _group;
    private byte? _activeMode;

    public FanFamilyId Family => FanFamilyId.Etron;
    public bool HasOwnedTable => false;
    public bool RequiresResumeOwnershipProof => false;
    public bool IsAvailable => _qualified is { IsInitialized: true } device && ReferenceEquals(device, backendProvider());

    public bool TryQualify(out int group, out string? detail)
    {
        lock (_gate)
        {
            _qualified = null;
            _activeMode = null;
            group = 0;
            detail = "ZGWB-E identity, ERAM or active factory slot unverified.";
            var identity = wmi.GetSystemIdentity();
            if (!EtronFanReference.Matches(identity) || backendProvider() is not { IsInitialized: true } device ||
                !device.TryReadIteEcChipId(out ushort chip, out _, out _) || chip != QuantaEcFanRegisters.ExpectedChipId ||
                !AcerEramRegion.TryResolveVerified(device, identity.Model, out ulong address, out _) ||
                address != AcerEramRegion.Phn1671Base || !getMode(out byte mode) ||
                !ReadFactory(device, mode, out group)) return false;
            _group = group;
            _qualified = device;
            detail = $"ZGWB-E factory slot verified for group {group}.";
            return true;
        }
    }

    private bool ReadFactory(PreySenseDriverBackend device, byte mode, out int group)
    {
        group = 0;
        if (!QuantaEcSnapshotReader.TryReadCoherentSnapshot(device, QuantaEcFanRegisters.TableBaseAddress,
                EtronFanReference.TableLength, ReadSelectors, out (byte Selector, byte Fanm, byte Slot) sel,
                out byte[] bytes, out _)) return false;
        group = sel.Selector & 3;
        return EtronFanReference.MatchesFactory(mode, group, sel.Fanm, sel.Slot, bytes);

        bool ReadSelectors(out (byte, byte, byte) result, out string detail)
        {
            result = default;
            detail = string.Empty;
            if (!getMode(out byte current) || current != mode ||
                !device.TryReadIteEcXramByte(QuantaEcFanRegisters.VariantSelectorAddress, out byte selector, out detail) ||
                !device.TryReadIteEcXramByte(QuantaEcFanRegisters.FanmAddress, out byte fanm, out detail) ||
                !device.TryReadIteEcXramByte(QuantaEcFanRegisters.LoadedSlotAddress, out byte slot, out detail))
                return false;
            result = (selector, fanm, slot);
            return true;
        }
    }

    public bool TrySetBoost(byte mode, int group, byte cpu, byte gpu)
    {
        lock (_gate)
        {
            if (!IsAvailable || _qualified is not { } device || group != _group ||
                !QuantaFanSlotMapping.BalancedFirst.TryGetSlot(mode, out int fanm)) return false;
            if (_activeMode != mode || !wmi.TryGetLastCustomSpeeds(out _, out _))
            {
                _activeMode = null;
                if (!ReadFactory(device, mode, out int current) || current != group ||
                    !wmi.EnsureCustomFanBehavior()) return false;
            }
            if (!TryUpdate(device, group, fanm, cpu, gpu))
            {
                _activeMode = null;
                wmi.InvalidateFanTargets();
                return false;
            }
            _activeMode = mode;
            wmi.NoteDirectFanSpeeds(cpu, gpu);
            return true;
        }
    }

    internal static bool TryUpdate(IPhysicalMemoryByteAccess memory, int group, int fanm, byte cpu, byte gpu)
    {
        const ulong eram = AcerEramRegion.Phn1671Base;
        const ulong cpuAddress = eram + DirectEcFanBoostController.CpuBoostEramOffset;
        const ulong gpuAddress = eram + DirectEcFanBoostController.GpuBoostEramOffset;

        bool OwnsCustom() =>
            memory.ReadPhysicalByte(eram + 0x4E, out byte selector) && (selector & 3) == group &&
            memory.ReadPhysicalByte(eram + 0x54, out byte mode) && mode == fanm &&
            memory.ReadPhysicalByte(eram + 0x63, out byte max) && (max & 0x10) == 0 &&
            memory.ReadPhysicalByte(eram + DirectEcFanBoostController.CustomFlagsEramOffset, out byte flags) &&
            (flags & 0x30) == 0x30 &&
            memory.ReadPhysicalByte(eram + DirectEcFanBoostController.FanModeMirrorEramOffset, out byte mirror) &&
            mirror == DirectEcFanBoostController.FanModeMirrorCustom;

        return FactoryBoostWriter.TryUpdate(memory, cpuAddress, gpuAddress, cpu, gpu, OwnsCustom);
    }

    public bool TryVerifyFactoryTable(byte mode, int group, out string detail)
    {
        lock (_gate)
        {
            bool ok = IsAvailable && group == _group && ReadFactory(_qualified!, mode, out int current) && current == group;
            detail = ok ? "ZGWB-E factory table verified." : "ZGWB-E factory table unverified.";
            return ok;
        }
    }

    public bool TryReadLiveFactoryTable(byte mode, int group, out FactoryFanTable? table, out string? detail)
    {
        table = TryVerifyFactoryTable(mode, group, out string result) ? EtronFanReference.GetFactoryTable(mode, group) : null;
        detail = result;
        return table is not null;
    }

    public bool TryApplyTable(byte mode, ReadOnlySpan<byte> bytes, out string detail)
    {
        detail = "ZGWB-E table writes are disabled.";
        return false;
    }

    public bool TryRestoreFactoryTable(byte mode, int group, out string detail) =>
        TryVerifyFactoryTable(mode, group, out detail);

    public bool TryEncodeFirmwareProfile(FanCurveProfile profile, FactoryFanTable factory, out byte[] bytes, out string? error)
    {
        bytes = [];
        error = "ZGWB-E table writes are disabled.";
        return false;
    }

    public bool VerifyOwnedTableAfterResume(byte mode, int group, ReadOnlySpan<byte> bytes) => false;
}
