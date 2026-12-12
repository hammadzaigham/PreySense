namespace PreySense.Mode;

/// <summary>Vantage_ARX ZPD EC 1.09 tables from Acer PH18-73 BIOS V1.54.</summary>
internal static class ZpdFanReference
{
    public const int MaximumRpm = 5000;

    public static bool IsModel(string? model) =>
        string.Equals(model?.Trim(), "Predator PH18-73", StringComparison.OrdinalIgnoreCase) ||
        string.Equals(model?.Trim(), "PH18-73", StringComparison.OrdinalIgnoreCase);

    public static bool Matches(FanReferenceIdentity? identity) =>
        identity is { EcVersion: "1.09" } && IsModel(identity.Model) &&
        string.Equals(identity.BoardProduct?.Trim(), "Vantage_ARX", StringComparison.OrdinalIgnoreCase) &&
        string.Equals(identity.BiosVersion?.Trim().TrimStart('V', 'v'), "1.54", StringComparison.Ordinal);

    public static ZpcFanTable GetFactoryTable(byte fanm, int variantBit) =>
        ZpcFanReference.DecodeTable(Convert.FromHexString(DistinctTables[SlotToDistinctTable[
            ZpcFanReference.GetFactorySlot(fanm, variantBit)]]));

    // Vantage DSDT _Q30 copies the mode index to CAUM. HIDA assigns it to FANM before EC command 0x83.
    internal static int GetExpectedFanm(byte wmiMode) => wmiMode switch
    {
        0x05 => 0, // Turbo
        0x04 => 1, // Performance
        0x01 => 2, // Balanced
        0x00 => 3, // Quiet
        0x06 => 4, // Eco
        _ => -1
    };

    private static readonly int[] SlotToDistinctTable = [0, 1, 2, 3, 3, 0, 1, 4, 5, 5];

    // ZPD image at capsule offset 0x1E7E30. The ten tables start at EC offset 0x10148.
    private static readonly string[] DistinctTables =
    [
        "00ff300037000000000001010539263c2606720672010205422f4136089808980103ff4838463b0a8c0abe0004ff4e414b400d160d160005ff55477f4510cc10cc0006ff7f4d7f7f138813880007ff7f7f7f7f138813880008ff7f7f7f7f138813880009ff7f7f7f7f13881388000aff7f7f7f7f1388138800",
        "00ff2e003600000000000101053326392605dc05dc010205382d3c35067206720103053b323f38070807080104053e37423b08020802010505423a453e089808980106ff463d4841096009920007ff4b414b440a8c0abe0008ff50457f470bb80bb80009ff7f4a7f7f0d160d16000aff7f7f7f7f1388138800",
        "00ff360035000000000001010a392638260546057801020a3c353b3405dc05dc01030a3f383e370672067201040a433b423a0708070801050a473e463d080208020106054c424b410898089800070551465045096009920008ff7f4b7f4a0a8c0abe0009ff7f7f7f7f0a8c0abe000aff7f7f7f7f1388138800",
        "00ff3a0037000000000001010540263c260546057801020547393f3605dc05dc0103054f3f423b067206720104055846463e070807080105057f4e4a41079e079e0106057f7f7f45089808980107ff7f7f7f7f089808980008ff7f7f7f7f089808980009ff7f7f7f7f08980898000aff7f7f7f7f1388138800",
        "00ff360035000000000001010a392638260546057801020a3c353b3405dc05dc01030a3f383e370672067201040a433b423a0708070801050a473e463d080208020106054c424b410898089800070551465045096009920008ff7f4b564a0a8c0abe0009ff7f7f7f4f0bb80bb8000aff7f7f7f7f1388138800",
        "00ff3a0037000000000001010540263c260546057801020547393f3605dc05dc0103054f3f423b067206720104055846463e070807080105057f4e4a41079e079e0106057f7f5645089808980007ff7f7f7f490a8c0abe0008ff7f7f7f7f0a8c0abe0009ff7f7f7f7f0a8c0abe000aff7f7f7f7f1388138800",
    ];
}
