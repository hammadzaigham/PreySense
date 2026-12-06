using System.Collections.Frozen;
using System.Collections.Generic;

namespace PreySense.Core.Hardware;

/// <summary>
/// Documented Intel MCHBAR address-bit layouts used for package RAPL MMIO discovery.
/// Catalog merges PreySense-qualified IDs with the source-backed host-bridge set from
/// erpalma/throttled (<c>MCHBAR_ADDRESS_MASKS_BY_PCI_DEVICE</c>, MIT, revision
/// <c>22a331eed803</c>), cross-checked against coreboot / Linux igen6 family groupings.
/// Unknown Intel bridges stay rejected; enable-bit and non-zero base checks remain required.
/// </summary>
public enum IntelMchbarAddressLayout
{
    /// <summary>Address bits 38:15 (32 KiB). Kaby/Coffee/Whiskey/Comet/Jasper Lake.</summary>
    Bits39To15 = 0,

    /// <summary>Address bits 38:17 (128 KiB). Tiger Lake.</summary>
    Bits39To17 = 1,

    /// <summary>Address bits 41:17. Alder / Raptor / Meteor / Arrow / Panther Lake families.</summary>
    Bits42To17 = 2,
}

public static class IntelMchbarLayouts
{
    public const ulong MaskBits39To15 = HardwareDefinitions.Pci.MchbarMaskBits39To15;
    public const ulong MaskBits39To17 = HardwareDefinitions.Pci.MchbarMaskBits39To17;
    public const ulong MaskBits42To17 = HardwareDefinitions.Pci.MchbarMaskBits42To17;

    /// <summary>Intel vendor ID in PCI config dword 0 (low 16 bits).</summary>
    public const ushort IntelVendorId = HardwareDefinitions.Pci.IntelVendorId;

    private static readonly FrozenDictionary<ushort, IntelMchbarAddressLayout> LayoutsByDeviceId =
        new Dictionary<ushort, IntelMchbarAddressLayout>
        {
            // Bits 38:15 — Kaby / Coffee / Whiskey / Comet / Jasper (throttled + coreboot cannonlake/JSL).
            [0x3E0F] = IntelMchbarAddressLayout.Bits39To15,
            [0x3E10] = IntelMchbarAddressLayout.Bits39To15,
            [0x3E18] = IntelMchbarAddressLayout.Bits39To15,
            [0x3E1F] = IntelMchbarAddressLayout.Bits39To15,
            [0x3E20] = IntelMchbarAddressLayout.Bits39To15,
            [0x3E30] = IntelMchbarAddressLayout.Bits39To15,
            [0x3E31] = IntelMchbarAddressLayout.Bits39To15,
            [0x3E32] = IntelMchbarAddressLayout.Bits39To15,
            [0x3E33] = IntelMchbarAddressLayout.Bits39To15,
            [0x3E34] = IntelMchbarAddressLayout.Bits39To15,
            [0x3E35] = IntelMchbarAddressLayout.Bits39To15,
            [0x3EC2] = IntelMchbarAddressLayout.Bits39To15,
            [0x3EC4] = IntelMchbarAddressLayout.Bits39To15,
            [0x3EC6] = IntelMchbarAddressLayout.Bits39To15,
            [0x3ECA] = IntelMchbarAddressLayout.Bits39To15,
            [0x3ECC] = IntelMchbarAddressLayout.Bits39To15,
            [0x3ED0] = IntelMchbarAddressLayout.Bits39To15,
            [0x4E12] = IntelMchbarAddressLayout.Bits39To15,
            [0x4E14] = IntelMchbarAddressLayout.Bits39To15,
            [0x4E22] = IntelMchbarAddressLayout.Bits39To15,
            [0x4E24] = IntelMchbarAddressLayout.Bits39To15,
            [0x4E26] = IntelMchbarAddressLayout.Bits39To15,
            [0x4E28] = IntelMchbarAddressLayout.Bits39To15,
            [0x5914] = IntelMchbarAddressLayout.Bits39To15,
            [0x9B33] = IntelMchbarAddressLayout.Bits39To15,
            [0x9B43] = IntelMchbarAddressLayout.Bits39To15,
            [0x9B44] = IntelMchbarAddressLayout.Bits39To15,
            [0x9B51] = IntelMchbarAddressLayout.Bits39To15,
            [0x9B53] = IntelMchbarAddressLayout.Bits39To15,
            [0x9B54] = IntelMchbarAddressLayout.Bits39To15,
            [0x9B55] = IntelMchbarAddressLayout.Bits39To15,
            [0x9B60] = IntelMchbarAddressLayout.Bits39To15,
            [0x9B61] = IntelMchbarAddressLayout.Bits39To15,
            [0x9B63] = IntelMchbarAddressLayout.Bits39To15,
            [0x9B64] = IntelMchbarAddressLayout.Bits39To15,
            [0x9B71] = IntelMchbarAddressLayout.Bits39To15,
            [0x9B73] = IntelMchbarAddressLayout.Bits39To15,

            // Bits 38:17 — Tiger Lake (Linux igen6 tgl_cfg / coreboot TGL).
            [0x9A02] = IntelMchbarAddressLayout.Bits39To17,
            [0x9A04] = IntelMchbarAddressLayout.Bits39To17,
            [0x9A12] = IntelMchbarAddressLayout.Bits39To17,
            [0x9A14] = IntelMchbarAddressLayout.Bits39To17,
            [0x9A26] = IntelMchbarAddressLayout.Bits39To17,
            [0x9A36] = IntelMchbarAddressLayout.Bits39To17,

            // Bits 41:17 — Alder / Raptor / Meteor / Arrow / Panther (throttled + PreySense-qualified).
            [0x4601] = IntelMchbarAddressLayout.Bits42To17,
            [0x4602] = IntelMchbarAddressLayout.Bits42To17,
            [0x4621] = IntelMchbarAddressLayout.Bits42To17,
            [0x4630] = IntelMchbarAddressLayout.Bits42To17,
            [0x4637] = IntelMchbarAddressLayout.Bits42To17,
            [0x463B] = IntelMchbarAddressLayout.Bits42To17,
            [0x4640] = IntelMchbarAddressLayout.Bits42To17,
            [0x4641] = IntelMchbarAddressLayout.Bits42To17,
            [0x4647] = IntelMchbarAddressLayout.Bits42To17,
            [0x4648] = IntelMchbarAddressLayout.Bits42To17,
            [0x4649] = IntelMchbarAddressLayout.Bits42To17,
            [0x4660] = IntelMchbarAddressLayout.Bits42To17,
            [0x4668] = IntelMchbarAddressLayout.Bits42To17,
            [0x7D01] = IntelMchbarAddressLayout.Bits42To17,
            [0x7D02] = IntelMchbarAddressLayout.Bits42To17,
            [0x7D06] = IntelMchbarAddressLayout.Bits42To17,
            [0x7D14] = IntelMchbarAddressLayout.Bits42To17,
            [0x7D1C] = IntelMchbarAddressLayout.Bits42To17,
            [0x7D20] = IntelMchbarAddressLayout.Bits42To17,
            [0x7D21] = IntelMchbarAddressLayout.Bits42To17,
            [0x7D22] = IntelMchbarAddressLayout.Bits42To17,
            [0x7D23] = IntelMchbarAddressLayout.Bits42To17,
            [0x7D24] = IntelMchbarAddressLayout.Bits42To17,
            [0x7D2D] = IntelMchbarAddressLayout.Bits42To17,
            [0x7D2F] = IntelMchbarAddressLayout.Bits42To17,
            [0x7D30] = IntelMchbarAddressLayout.Bits42To17,
            [0xA700] = IntelMchbarAddressLayout.Bits42To17,
            [0xA701] = IntelMchbarAddressLayout.Bits42To17,
            [0xA702] = IntelMchbarAddressLayout.Bits42To17,
            [0xA703] = IntelMchbarAddressLayout.Bits42To17,
            [0xA704] = IntelMchbarAddressLayout.Bits42To17,
            [0xA705] = IntelMchbarAddressLayout.Bits42To17,
            [0xA706] = IntelMchbarAddressLayout.Bits42To17,
            [0xA707] = IntelMchbarAddressLayout.Bits42To17,
            [0xA708] = IntelMchbarAddressLayout.Bits42To17,
            [0xA716] = IntelMchbarAddressLayout.Bits42To17,
            [0xA718] = IntelMchbarAddressLayout.Bits42To17,
            [0xA719] = IntelMchbarAddressLayout.Bits42To17,
            [0xA728] = IntelMchbarAddressLayout.Bits42To17,
            [0xA729] = IntelMchbarAddressLayout.Bits42To17,
            [0xA72A] = IntelMchbarAddressLayout.Bits42To17,
            [0xA740] = IntelMchbarAddressLayout.Bits42To17,
            [0xB002] = IntelMchbarAddressLayout.Bits42To17,
        }.ToFrozenDictionary();

    public static int CatalogCount => LayoutsByDeviceId.Count;

    public static ulong GetAddressMask(IntelMchbarAddressLayout layout) => layout switch
    {
        IntelMchbarAddressLayout.Bits39To15 => MaskBits39To15,
        IntelMchbarAddressLayout.Bits39To17 => MaskBits39To17,
        IntelMchbarAddressLayout.Bits42To17 => MaskBits42To17,
        _ => 0UL,
    };

    public static bool TryGetLayout(ushort deviceId, out IntelMchbarAddressLayout layout) =>
        LayoutsByDeviceId.TryGetValue(deviceId, out layout);

    public static bool TryGetLayoutFromConfigId(uint configId, out ushort deviceId, out IntelMchbarAddressLayout layout)
    {
        deviceId = (ushort)(configId >> 16);
        layout = default;
        if ((configId & 0xFFFF) != IntelVendorId)
            return false;
        return TryGetLayout(deviceId, out layout);
    }

    public static bool TryDecodeBase(uint configId, uint low, uint high, out ulong address)
    {
        address = 0;
        if ((low & 1) == 0)
            return false;
        if (!TryGetLayoutFromConfigId(configId, out _, out var layout))
            return false;
        ulong mask = GetAddressMask(layout);
        if (mask == 0)
            return false;
        address = (((ulong)high << 32) | low) & mask;
        return address != 0;
    }
}
