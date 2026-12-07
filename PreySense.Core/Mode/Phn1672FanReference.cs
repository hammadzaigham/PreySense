namespace PreySense.Mode;

/// <summary>
/// Read-only Compal/ENE 8051 EC fan reference decoded from Predator PHN16-72
/// (<c>EQE_RTX</c> / <c>JH63T</c>, <c>JH83T</c>, BIOS V1.20, EC 1.15).
/// <para>
/// Unlike Quanta ITE EC families (Neo16S/Macan/Compass/Discovery/Zpc), this firmware stores
/// thermal fan curves exclusively in read-only EC ROM (<c>MOVC A, @A+DPTR</c>) and leaves the
/// ACPI <c>FTBL</c> mailbox byte (<c>0xFE0B085C</c> / XRAM <c>0xF45C</c>) unwired. Native EC RPM
/// fan curves therefore remain intentionally gated until/unless writable XRAM firmware exists.
/// </para>
/// </summary>
public static class Phn1672FanReference
{
    public const string Model = "Predator PHN16-72";
    public const string ShortModel = "PHN16-72";
    public const string BoardProduct = "EQE_RTX";
    public const string EcProjectCode = "JH63T";
    public const string AltEcProjectCode = "JH83T";
    public const string VerifiedBiosVersion = "V1.20";
    public const string VerifiedEcVersion = "1.15";
    public const string EcSignature = "EnE-NMND----";
    public const string EcTableHeader = "KaFAN_HEADJH63T";
    public const string EcSha256 = "b2c8068152176da9a2947435802116debf03419749b31e6b2a35dca6bdf33c9d";
    public const int EcImageSizeBytes = 163_840;

    /// <summary>ACPI <c>PECM</c>/<c>ECMM</c>/<c>ECCD</c> SystemMemory base aliasing EC XRAM <c>0xF400..0xFFFF</c>.</summary>
    public const ulong PecmMmioBaseAddress = 0xFE0B0800UL;
    public const ushort XramMappedBase = 0xF400;

    // Verified PECM/ECMM offsets (map linearly to XRAM 0xF400 + offset).
    public const ushort G2frOffset = 0x0011;
    public const ushort C1frOffset = 0x0013;
    public const ushort G1frOffset = 0x0015;
    public const ushort FanBehaviorGpuOffset = 0x0021;
    public const ushort FanBehaviorCpuOffset = 0x0022;
    public const ushort OpmsOffset = 0x002C;
    public const ushort CpufOffset = 0x0037;
    public const ushort GpufOffset = 0x003A;
    public const ushort Gpu2Offset = 0x003B;
    public const ushort TkstOffset = 0x005B;
    public const ushort FtblOffset = 0x005C;
    public const ushort EribOffset = 0x005D;
    public const ushort EcmCustomFlagOffset = 0x00AB;
    public const ushort PerFanStructBaseOffset = 0x00D9;
    public const int PerFanStructStrideBytes = 0x27;
    public const ushort EccdMailboxOffset = 0x0582;

    // Immutable ROM addresses accessed via 8051 MOVC A, @A+DPTR.
    public const ushort RomVariantSelectorXram = 0xF750;
    public const ushort RomFan1DutyTableF750Eq08Address = 0x5E94;
    public const ushort RomFan2DutyTableF750Eq08Address = 0x5EF8;
    public const ushort RomFan1DutyTableDefaultAddress = 0x5F5C;
    public const ushort RomFan2DutyTableDefaultAddress = 0x5FC0;
    public const ushort RomFan2PairTableAAddress = 0x6024;
    public const ushort RomFan2PairTableBAddress = 0x603C;
    public const ushort RomThermalLimitTablesAddress = 0x6054;
    public const int RomDutyCurveLength = 100;
    public const int RomPairTableEntryCount = 12;
    public const int RomThermalLimitGroupCount = 4;
    public const int RomThermalLimitGroupBytes = 6;

    // 0x5E94 (100 B): XRAM 0xF750 == 0x08, Fan 1 duty % lookup table.
    private static readonly byte[] s_romFan1DutyF750Eq08 =
    [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9,
        10, 11, 12, 13, 14, 16, 17, 17, 18, 19,
        20, 21, 22, 23, 24, 26, 27, 28, 29, 30,
        31, 33, 34, 35, 37, 38, 40, 42, 43, 44,
        45, 46, 53, 53, 54, 54, 55, 56, 57, 64,
        65, 66, 67, 67, 71, 73, 74, 76, 78, 84,
        85, 86, 87, 88, 89, 90, 91, 92, 93, 94,
        95, 96, 97, 98, 99, 100, 100, 100, 100, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100
    ];

    // 0x5EF8 (100 B): XRAM 0xF750 == 0x08, Fan 2 duty % lookup table.
    private static readonly byte[] s_romFan2DutyF750Eq08 =
    [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9,
        10, 13, 15, 17, 18, 20, 21, 22, 23, 24,
        26, 27, 28, 30, 32, 33, 34, 36, 38, 39,
        40, 41, 43, 44, 47, 48, 50, 50, 51, 55,
        56, 56, 56, 60, 64, 66, 66, 67, 68, 69,
        71, 74, 75, 77, 80, 86, 90, 92, 93, 93,
        94, 95, 96, 97, 98, 99, 100, 100, 100, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100
    ];

    // 0x5F5C (100 B): XRAM 0xF750 != 0x08, Fan 1 duty % lookup table.
    private static readonly byte[] s_romFan1DutyDefault =
    [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9,
        10, 11, 12, 13, 14, 16, 17, 18, 19, 19,
        20, 21, 22, 24, 25, 26, 27, 28, 29, 31,
        32, 33, 34, 36, 38, 40, 41, 42, 43, 44,
        46, 47, 48, 50, 52, 54, 55, 56, 64, 64,
        65, 66, 67, 69, 71, 75, 77, 78, 79, 80,
        85, 86, 87, 88, 89, 90, 91, 92, 93, 94,
        95, 96, 97, 98, 99, 100, 100, 100, 100, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100
    ];

    // 0x5FC0 (100 B): XRAM 0xF750 != 0x08, Fan 2 duty % lookup table.
    private static readonly byte[] s_romFan2DutyDefault =
    [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9,
        10, 13, 15, 17, 18, 20, 21, 22, 23, 24,
        26, 27, 28, 30, 32, 33, 34, 36, 38, 39,
        40, 42, 43, 44, 46, 48, 50, 50, 52, 55,
        56, 56, 57, 60, 64, 66, 66, 67, 68, 70,
        71, 74, 75, 77, 80, 82, 84, 86, 88, 90,
        91, 92, 93, 94, 95, 96, 97, 98, 99, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
        100, 100, 100, 100, 100, 100, 100, 100, 100, 100
    ];

    // 0x6024 (24 B): 12 x 2-byte Fan 2 ROM pair table A.
    private static readonly byte[] s_romFan2PairTableA =
    [
        18, 14, 20, 17, 21, 21, 24, 22, 26, 23, 29, 26,
        34, 32, 36, 33, 41, 38, 47, 42, 53, 49, 58, 52
    ];

    // 0x603C (24 B): 12 x 2-byte Fan 2 ROM pair table B.
    private static readonly byte[] s_romFan2PairTableB =
    [
        19, 13, 20, 17, 22, 20, 24, 21, 27, 24, 30, 26,
        33, 32, 37, 33, 41, 38, 47, 42, 53, 49, 58, 52
    ];

    // 0x6054..0x606B (24 B): 4 x 6-byte ROM thermal limit tables indexed by OPMS.
    private static readonly byte[] s_romThermalLimitTables =
    [
        58, 61, 59, 62, 60, 63,
        66, 73, 67, 74, 68, 75,
        63, 69, 64, 70, 65, 71,
        61, 68, 62, 69, 63, 70
    ];

    public static bool IsModel(string? value) =>
        value?.Trim() is { } model &&
        (model.Equals(Model, StringComparison.OrdinalIgnoreCase) ||
         model.Equals(ShortModel, StringComparison.OrdinalIgnoreCase));

    public static bool MatchesBoard(string? boardProduct)
    {
        if (string.IsNullOrWhiteSpace(boardProduct))
            return true;

        string trimmed = boardProduct.Trim();
        return trimmed.Equals(BoardProduct, StringComparison.OrdinalIgnoreCase) ||
               trimmed.Equals(EcProjectCode, StringComparison.OrdinalIgnoreCase) ||
               trimmed.Equals(AltEcProjectCode, StringComparison.OrdinalIgnoreCase);
    }

    public static bool IsVerifiedEc(string? ecVersion) =>
        ecVersion?.Trim() is VerifiedEcVersion;

    public static bool MatchesModel(FanReferenceIdentity? identity) =>
        identity is not null &&
        IsModel(identity.Model) &&
        MatchesBoard(identity.BoardProduct);

    public static bool Matches(FanReferenceIdentity? identity) =>
        MatchesModel(identity) &&
        IsVerifiedEc(identity?.EcVersion);

    public static ushort MmioToXramAddress(ushort mmioOffset) =>
        checked((ushort)(XramMappedBase + mmioOffset));

    public static ulong XramToMmioAddress(ushort mmioOffset) =>
        PecmMmioBaseAddress + mmioOffset;

    public static ReadOnlySpan<byte> GetRomDutyCurve(bool gpu, bool isF750Variant08) =>
        (gpu, isF750Variant08) switch
        {
            (false, true) => s_romFan1DutyF750Eq08,
            (true, true) => s_romFan2DutyF750Eq08,
            (false, false) => s_romFan1DutyDefault,
            (true, false) => s_romFan2DutyDefault
        };

    public static byte LookupRomDutyPercent(int index, bool gpu, bool isF750Variant08)
    {
        ReadOnlySpan<byte> table = GetRomDutyCurve(gpu, isF750Variant08);
        int clamped = Math.Clamp(index, 0, table.Length - 1);
        return table[clamped];
    }

    public static ReadOnlySpan<byte> GetRomFan2PairTable(bool secondaryVariant) =>
        secondaryVariant ? s_romFan2PairTableB : s_romFan2PairTableA;

    public static ReadOnlySpan<byte> GetRomThermalLimitGroup(int groupIndex)
    {
        if ((uint)groupIndex >= RomThermalLimitGroupCount)
            throw new ArgumentOutOfRangeException(nameof(groupIndex), groupIndex, "Thermal limit group index must be 0..3.");
        return s_romThermalLimitTables.AsSpan(groupIndex * RomThermalLimitGroupBytes, RomThermalLimitGroupBytes);
    }

    public static string BuildDiagnosticReason(FanReferenceIdentity? identity)
    {
        if (Matches(identity))
        {
            return $"{Model} ({BoardProduct} / {EcProjectCode} Compal-ENE EC {VerifiedEcVersion}): " +
                   "thermal fan tables are immutable ROM-only tables (no writable XRAM RPM table; Auto/Max WMI only)";
        }

        string ecLabel = string.IsNullOrWhiteSpace(identity?.EcVersion)
            ? "unknown"
            : identity.EcVersion.Trim();
        return $"{Model} (unverified EC version '{ecLabel}'; native EC fan tables unavailable — Auto/Max WMI only)";
    }

    /// <summary>
    /// Resolves PHN16-72 strictly as unsupported/gated for native EC fan tables while attaching
    /// accurate Compal/ENE 8051 diagnostics instead of a generic Quanta fallback message.
    /// </summary>
    public static FanReferenceResolution ResolveGated(FanReferenceIdentity identity) =>
        FanReferenceResolver.Unsupported(identity, BuildDiagnosticReason(identity));
}
