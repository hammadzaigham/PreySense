using PreySense.Core.Hardware;

namespace PreySense.Mode;

/// <summary>Read-only factory tables from the Macan V1.28 capsule, ZBJ-ACD EC 1.08.</summary>
public static class MacanFanReference
{
    public const ushort TableAddress = 0x0800;
    public const ushort VariantSelectorAddress = 0x054E;
    public const ushort FanModeAddress = 0x0554;
    public const ushort LoadedSlotAddress = 0x016F;
    private const int SlotCountPerGroup = 5;
    private const int GroupCount = 4;

    internal static bool IsModel(string? model) =>
        string.Equals(model?.Trim(), "Predator PHN16-73", StringComparison.OrdinalIgnoreCase) ||
        string.Equals(model?.Trim(), "PHN16-73", StringComparison.OrdinalIgnoreCase);

    public static bool Matches(FanReferenceIdentity? identity) =>
        identity is not null && IsModel(identity.Model) &&
        string.Equals(identity.BoardProduct?.Trim(), "Macan_ARX", StringComparison.OrdinalIgnoreCase) &&
        string.Equals(identity.BiosVersion?.Trim(), "V1.28", StringComparison.OrdinalIgnoreCase) &&
        identity.EcVersion?.Trim() is "1.08" or "1.8";

    internal static int DecodeCoolingGroup(byte selector) => (selector & 7) switch
    {
        0 => 0,
        1 => 1,
        2 or 4 or 6 => 2,
        _ => 3
    };

    public static bool TryReadCoolingGroup(PreySenseDriverBackend backend, out int group, out string? detail)
    {
        group = 0;
        if (!backend.TryReadIteEcChipId(out ushort chip, out _, out _) || chip != 0x5570)
        {
            detail = "Macan fan reference requires ITE IT5570.";
            return false;
        }

        if (!backend.TryReadIteEcXramByte(VariantSelectorAddress, out byte selector, out string error))
        {
            detail = error;
            return false;
        }

        group = DecodeCoolingGroup(selector);
        detail = $"XRAM 0x{VariantSelectorAddress:X4} bits 0–2 = {selector & 7}, cooling group {group}";
        return true;
    }

    internal static FactoryFanPreviewCurve? GetPreview(byte wmiMode, int group)
    {
        var table = GetFactoryTable(wmiMode, group);
        if (table is null) return null;

        int[] cpuTemperatures = table.GetEditableControlTemperatures().ToArray();
        int[] gpuTemperatures = table.GetEditableControlTemperatures(gpu: true).ToArray();
        int[] cpuTargets = cpuTemperatures.Select(t => table.FactoryTargetRpm(table.FindRisingStage(t))).ToArray();
        int[] gpuTargets = gpuTemperatures.Select(t => table.FactoryTargetRpm(table.FindRisingStage(t, gpu: true), gpu: true)).ToArray();
        return new(wmiMode, table.ModeName, true, string.Empty, group,
            table.FactoryTargetRpm(0), table.FactoryTargetRpm(0, gpu: true),
            cpuTemperatures, cpuTargets, gpuTemperatures, gpuTargets, table.MaxCpuRpm, table.MaxGpuRpm);
    }

    internal static FactoryFanTable? GetFactoryTable(byte wmiMode, int group)
    {
        int slot = GetRelativeSlot(wmiMode);
        if (slot < 0 || (uint)group >= GroupCount)
            return null;

        byte[] records = Convert.FromHexString(FactoryRecords[group * SlotCountPerGroup + slot]);
        return FactoryFanReference.TryDecodeLiveXramTable(records, wmiMode, group, out var table, out _)
            ? table
            : null;
    }

    internal static int GetRelativeSlot(byte wmiMode) => wmiMode switch
    {
        0x05 => 0,
        0x04 => 1,
        0x01 => 2,
        0x00 => 3,
        0x06 => 4,
        _ => -1
    };

    internal static bool MatchesFactoryRecords(int loadedSlot, ReadOnlySpan<byte> records) =>
        (uint)loadedSlot < FactoryRecords.Length &&
        records.SequenceEqual(Convert.FromHexString(FactoryRecords[loadedSlot]));

    internal static string ReadLiveTable(PreySenseDriverBackend? backend)
    {
        if (backend is null || !backend.IsInitialized)
            return "PreySenseDriver is unavailable.";
        if (!backend.TryReadIteEcChipId(out ushort chip, out _, out _) || chip != 0x5570)
            return "Macan fan diagnostics require ITE IT5570.";

        byte[] first = new byte[NativeFanTableLayout.StandardSnapshotLength];
        byte[] second = new byte[first.Length];
        if (!ReadSelectors(out var before) ||
            !backend.TryReadIteEcXramBytes(TableAddress, first, out _) ||
            !backend.TryReadIteEcXramBytes(TableAddress, second, out _) ||
            !ReadSelectors(out var after))
            return "Could not read the Macan fan table or selectors.";
        if (before != after || !first.AsSpan().SequenceEqual(second))
            return "The Macan fan table changed during capture. Refresh after the mode settles.";

        int group = DecodeCoolingGroup(before.Sku);
        string description = $"FANM {before.Mode}, selector 0x{before.Sku:X2}, cooling group {group}, loaded slot {before.Slot}";
        int expectedSlot = group * SlotCountPerGroup + (before.Mode < SlotCountPerGroup ? before.Mode : 2);
        return expectedSlot == before.Slot && MatchesFactoryRecords(before.Slot, first)
            ? $"Factory bytes match ({description})."
            : $"Factory bytes differ ({description}). XRAM 0x0800–0x0883 {Convert.ToHexString(first)}";

        bool ReadSelectors(out (byte Sku, byte Mode, byte Slot) selectors)
        {
            selectors = default;
            return backend.TryReadIteEcXramByte(VariantSelectorAddress, out selectors.Sku, out _) &&
                backend.TryReadIteEcXramByte(FanModeAddress, out selectors.Mode, out _) &&
                backend.TryReadIteEcXramByte(LoadedSlotAddress, out selectors.Slot, out _);
        }
    }

    // Twenty 132-byte tables at EC image offset 0x10160. EC SHA-256:
    // e6532bf2204f26ebd3b11ebf00786f6771c0b07b85f6c5f911878e7495203a0d
    private static readonly string[] FactoryRecords =
    [
        "00ff37003700000000000101053c203c26083408660102054136413609f609f60103ff463b453b0bea0bea0004ff4b4049400ed80ed80005ff50454f4412c012c00006ff7f4a5648157c157c0007ff7f7f7f5218ce18060008ff7f7f7f7f18ce18060009ff7f7f7f7f18ce1806000aff7f7f7f7f18ce1806000bff7f7f7f7f18ce180600",
        "00ff2d0037000000000001010533203a26073a073a010205382c3d36083408660103053b324239092e092e0104053e37443c09f609f6010505423a47410abe0abe0106ff463d4a430bea0bea0007ff4b414c460d480d480008ff7f454e490ed80ed80009ff7f7f7f4b10cc10cc000aff7f7f7f7f10cc10cc000bff7f7f7f7f18ce180600",
        "00ff2d003500000000000101053b203a2607080708010205402c3f34073a073a010305443a443908340866010405483f483e092e092e0105054b434c4309f609f60106054e474f470abe0abe0007057f4a7f4b0bea0bea0008057f7f7f7f0bea0bea0009ff7f7f7f7f0bea0bea000aff7f7f7f7f0bea0bea000bff7f7f7f7f18ce180600",
        "00ff2d003800000000000101053d203d2607080708010205422c4037073a073a010305473c443c083408660104057f41483f092e092e0105057f7f504309f609f60106057f7f7f470abe0abe0007ff7f7f7f7f0abe0abe0008ff7f7f7f7f0abe0abe0009ff7f7f7f7f0abe0abe000aff7f7f7f7f0abe0abe000bff7f7f7f7f18ce180600",
        "00ff2d003800000000000101053d203d2607080708010205422c4037073a073a010305473c443c083408660104057f41483f092e092e0105057f7f504309f609f60106057f7f7f470abe0abe0007ff7f7f7f7f0abe0abe0008ff7f7f7f7f0abe0abe0009ff7f7f7f7f0abe0abe000aff7f7f7f7f0abe0abe000bff7f7f7f7f18ce180600",
        "00ff37003700000000000101053c263c2607d007d001020541364136092e092e0103ff463b463b0b220b540004ff4b404b400e100e100005ff50455245122a122a0006ff7f4a554a151815180007ff7f7f7f4f190018060008ff7f7f7f7f190018060009ff7f7f7f7f19001806000aff7f7f7f7f19001806000bff7f7f7f7f1900180600",
        "00ff2e0037000000000001010533263a26073a073a010205382d3d3607d007d00103053b324039086608980104053e37433c092e092e010505423a463f09f60a280106ff463d4b420b220b540007ff4b414e450c800c800008ff7f45514a0e100e100009ff7f7f7f4d109a109a000aff7f7f7f7f109a109a000bff7f7f7f7f1900180600",
        "00ff36003500000000000101053b263a2606d606d601020540353f34073a073a010305443a443907d007d0010405483f483e086608980105054b434c43092e092e0106054e474f4709f60a280007057f4a524b0b220b540008057f7f7f4e0bb80bb80009ff7f7f7f7f0bb80bb8000aff7f7f7f7f0bb80bb8000bff7f7f7f7f1900180600",
        "00ff3c003c00000000000101054126412606d606d6010205463b463b073a073a0103054b404a4007d007d00104057f454e43086608980105057f7f5146092e092e0106057f7f7f4909f60a280007ff7f7f7f7f09f60a280008ff7f7f7f7f09f60a280009ff7f7f7f7f09f60a28000aff7f7f7f7f09f60a28000bff7f7f7f7f1900180600",
        "00ff3c003c00000000000101054126412606d606d6010205463b463b073a073a0103054b404a4007d007d00104057f454e43086608980105057f7f5146092e092e0106057f7f7f4909f60a280007ff7f7f7f7f09f60a280008ff7f7f7f7f09f60a280009ff7f7f7f7f09f60a28000aff7f7f7f7f09f60a28000bff7f7f7f7f1900180600",
        "00ff32002c00000000000101053c283029073007620102054037342d07e40816010305443d383108b608e801040548413c350ab40af00005ff4c4540390d700da20006ff7f49443d111c114e0007ff7f7f7f4113b013b00008ff7f7f7f7f13b013b00009ff7f7f7f7f13b013b0000aff7f7f7f7f13b013b0000bff7f7f7f7f13ec141e00",
        "00ff32002c00000000000101053c283029067206ae0102054037342d07300762010305443d383107e4081601040548413c3508b608e80105ff4c454039099c09d80106ff5049443d0ab40af00007ff7f4d48410bc20bfe0008ff7f7f56450d700da20009ff7f7f7f510f320f64000aff7f7f7f7f0f320f64000bff7f7f7f7f13ec141e00",
        "00ff32002c00000000000101053c28302905d2060e0102054037342d067206ae010305443d38310730076201040548413c3507e408160105ff4c45403908b608e80106ff7f49443d099c09d80007ff7f7f7f410ab40af00008ff7f7f7f7f0b680b7c0009ff7f7f7f7f0b680b7c000aff7f7f7f7f0b680b7c000bff7f7f7f7f13ec141e00",
        "00ff3c003000000000000101054032342d05d2060e010205443d3831067206ae01030548413c35073007620104057f45443907e408160105ff7f7f7f4108b608e80106ff7f7f7f7f08b608e80007ff7f7f7f7f08b608e80008ff7f7f7f7f08b608e80009ff7f7f7f7f08b608e8000aff7f7f7f7f08b608e8000bff7f7f7f7f13ec141e00",
        "00ff3c003000000000000101054032342d05d2060e010205443d3831067206ae01030548413c35073007620104057f45443907e408160105ff7f7f7f4108b608e80106ff7f7f7f7f08b608e80007ff7f7f7f7f08b608e80008ff7f7f7f7f08b608e80009ff7f7f7f7f08b608e8000aff7f7f7f7f08b608e8000bff7f7f7f7f13ec141e00",
        "00ff32002c00000000000101053c283029071207440102054037342d07da0802010305443d383108a208d401040548413c350abe0af00005ff4c4540390d660da20006ff7f49443d1112114e0007ff7f7f7f411360137e0008ff7f7f7f7f1360137e0009ff7f7f7f7f1360137e000aff7f7f7f7f1360137e000bff7f7f7f7f13ce140000",
        "00ff32002c00000000000101053c283029067206ae0102054037342d07120744010305443d383107da080201040548413c3508a208d40105ff4c45403909a609e20106ff5049443d0abe0af00007ff7f4d48410bea0c1c0008ff7f7f56450d660da20009ff7f7f7f510f280f6e000aff7f7f7f7f0f280f6e000bff7f7f7f7f13ce140000",
        "00ff32002c00000000000101053c28302905f006180102054037342d067206ae010305443d38310712074401040548413c3507da08020105ff4c45403908a208d40106ff7f49443d09a609e20007ff7f7f7f410abe0af00008ff7f7f7f7f0abe0af00009ff7f7f7f7f0abe0af0000aff7f7f7f7f0abe0af0000bff7f7f7f7f13ce140000",
        "00ff3c003000000000000101054032342d05f00618010205443d3831067206ae01030548413c35071207440104057f45443907da08020105ff7f7f484108a208d40106ff7f7f7f4509a609e20007ff7f7f7f7f09a609e20008ff7f7f7f7f09a609e20009ff7f7f7f7f09a609e2000aff7f7f7f7f09a609e2000bff7f7f7f7f13ce140000",
        "00ff3c003000000000000101054032342d05f00618010205443d3831067206ae01030548413c35071207440104057f45443907da08020105ff7f7f484108a208d40106ff7f7f7f4509a609e20007ff7f7f7f7f09a609e20008ff7f7f7f7f09a609e20009ff7f7f7f7f09a609e2000aff7f7f7f7f09a609e2000bff7f7f7f7f13ce140000",
    ];
}
