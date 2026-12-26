namespace PreySense.Mode;

/// <summary>ZGWB-E 1.05 ROM reference. The EC copies one of twenty slots to 0x0800.</summary>
public static class EtronFanReference
{
    internal const int TableLength = 12 * 10;

    public static bool IsModel(string? model) =>
        string.Equals(model?.Trim(), "Predator PH16-72", StringComparison.OrdinalIgnoreCase) ||
        string.Equals(model?.Trim(), "PH16-72", StringComparison.OrdinalIgnoreCase);

    internal static bool Matches(FanReferenceIdentity? identity) =>
        identity is not null && IsModel(identity.Model) &&
        string.Equals(identity.BoardProduct?.Trim(), "eTron_RTX", StringComparison.OrdinalIgnoreCase) &&
        string.Equals(identity.BiosVersion?.Trim(), "V1.11", StringComparison.OrdinalIgnoreCase) &&
        identity.EcVersion?.Trim() is "1.05" or "1.5";

    internal static FactoryFanTable? GetFactoryTable(byte mode, int group)
    {
        if (group is < 0 or > 3 || !QuantaFanSlotMapping.BalancedFirst.TryGetSlot(mode, out int fanm))
            return null;
        int slot = group * 5 + fanm;
        var stages = NativeFanTableBinaryCodec.DecodeStages(RawSlot(slot), 12, 10, hasFilterFlag: false);
        return new(WmiFanModeMapping.FormatName(mode), mode, group, fanm, 0x1013C + slot * TableLength,
            Array.AsReadOnly(stages), NativeFanTableLayout.Etron);
    }

    internal static bool MatchesFactory(byte mode, int group, byte fanm, byte slot, ReadOnlySpan<byte> bytes) =>
        group is >= 0 and < 4 && QuantaFanSlotMapping.BalancedFirst.TryGetSlot(mode, out int expected) &&
        expected == fanm && slot == group * 5 + fanm && bytes.SequenceEqual(RawSlot(slot));

    private static byte[] RawSlot(int slot) => Convert.FromHexString(Tables[SlotIndices[slot]]);

    private static ReadOnlySpan<byte> SlotIndices => [0, 1, 2, 3, 1, 4, 1, 2, 5, 1, 6, 7, 8, 9, 7, 6, 7, 8, 10, 7];

    private static readonly string[] Tables =
    [
        "00ff32002c00000000000105442d2f290708070802054733322d0794079403054a4535300848084804054d4838330910091005ff504b3b360a500a5006ff7f4e3e390adc0adc07ff7f7f7f3c0bfe0bfe08ff7f7f7f7f0bfe0bfe09ff7f7f7f7f0bfe0bfe0aff7f7f7f7f0bfe0bfe0bff7f7f7f7f16b21716",
        "00ff370039000000000001053c323c3707080708020540383f3a079407940305443d423d0848084804057f4145400910091005ff7f7f7f430a500a5006ff7f7f7f7f0a500a5007ff7f7f7f7f0a500a5008ff7f7f7f7f0a500a5009ff7f7f7f7f0a500a500aff7f7f7f7f0a500a500bff7f7f7f7f16b21716",
        "00ff32003400000000000105362d372f0708070802053a333a350794079403053e373d38084808480405423b403b0910091005ff463f433e0a500a5006ff4a4346410adc0adc07ff4d4749440bfe0bfe08ff7f4b4c470d660d6609ff7f7f7f4a0f000f000aff7f7f7f7f0f000f000bff7f7f7f7f16b21716",
        "00ff340034000000000001053830372f0848084802053c353a3509100910030540393d380a500a500405443d403b0bfe0bfe05ff4841433e0f000f0006ff4c4546411306130607ff7f4964441554155408ff7f7f7f6216b2171609ff7f7f7f7f16b217160aff7f7f7f7f16b217160bff7f7f7f7f16b21716",
        "00ff32003200000000000105442d352f070807080205473338330794079403054a453b360848084804054d483e390910091005ff504b413c0a500a5006ff7f4e443f0adc0adc07ff7f7f7f420bfe0bfe08ff7f7f7f7f0bfe0bfe09ff7f7f7f7f0bfe0bfe0aff7f7f7f7f0bfe0bfe0bff7f7f7f7f16b21716",
        "00ff370034000000000001053c32372f08480848020541383a35091009100305463d3d380a500a5004054a42403b0bfe0bfe05ff4e47433e0f000f0006ff524b46411306130607ff7f4f7f4416b2171608ff7f7f7f7f16b2171609ff7f7f7f7f16b217160aff7f7f7f7f16b217160bff7f7f7f7f16b21716",
        "00ff32003200000000000105462d352f06fe06fe0205493338330794079403054c453b36083e083e04054f483e390906090605ff524b413c0a3c0a3c06ff7f4e443f0b040b0407ff7f7f7f420c260c2608ff7f7f7f7f0c260c2609ff7f7f7f7f0c260c260aff7f7f7f7f0c260c260bff7f7f7f7f16b2173e",
        "00ff390039000000000001053e343c3706fe06fe0205423a3f3a079407940305463f423d083e083e04057f4345400906090605ff7f7f7f430a3c0a3c06ff7f7f7f7f0a3c0a3c07ff7f7f7f7f0a3c0a3c08ff7f7f7f7f0a3c0a3c09ff7f7f7f7f0a3c0a3c0aff7f7f7f7f0a3c0a3c0bff7f7f7f7f16b2173e",
        "00ff32003400000000000105362d372f06fe06fe02053a333a350794079403053e373d38083e083e0405423b403b0906090605ff463f433e0a3c0a3c06ff4a4346410b040b0407ff4d4749440c260c2608ff7f4b4c470d700d8409ff7f7f7f4a0f0a0f0a0aff7f7f7f7f0f0a0f0a0bff7f7f7f7f16b2173e",
        "00ff3a0034000000000001053f35372f083e083e0205443b3a3509060906030549403d380a3c0a3c04054e45403b0c260c2605ff524a433e0f0a0f0a06ff564f46411324132407ff7f5364441536153608ff7f7f7f6216b2171609ff7f7f7f7f16b217160aff7f7f7f7f16b217160bff7f7f7f7f16b2173e",
        "00ff3a0034000000000001053f35372f083e083e0205443b3a3509060906030549403d380a3c0a3c04054e45403b0c260c2605ff524a433e0f0a0f0a06ff564f46411324132407ff7f537f4416b2173e08ff7f7f7f7f16b2173e09ff7f7f7f7f16b2173e0aff7f7f7f7f16b2173e0bff7f7f7f7f16b2173e",
    ];
}
