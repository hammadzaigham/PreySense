namespace PreySense.Mode;

/// <summary>
/// Read-only Compal-8051 EC fan reference decoded from Predator PT314-51s
/// (<c>Clubman_TLM</c> / <c>GH47H</c>, BIOS V1.10 and V1.11, EC 1.08).
/// <para>
/// Both BIOS V1.10 and V1.11 carry the bit-identical 131,072-byte <c>$_IFLASH_EC_IMG_</c>
/// payload. Thermal fan curves reside in immutable EC ROM (<c>0x5D5C</c> descriptors pointing to
/// <c>0x583A..0x5D20</c>), and <c>FTBL</c> (<c>0xF45C</c> / <c>0xFE0B085C</c>) has 0 DPTR
/// references (<c>GetGamingFanTable(0x1)</c> returns <c>0x0</c>). Unlike PHN16-72, WMI Custom
/// (<c>CPUF</c>/<c>GPUF</c>) is wired in EC <c>0xF421</c>/<c>0xF422</c>, but only as a
/// <c>PSEE</c>-gated percentage headroom boost over ROM curves, not a writable native fan table.
/// Native EC tables and percentage-boost Custom therefore remain intentionally gated (WMI Auto/Max only).
/// </para>
/// </summary>
public static class ClubmanFanReference
{
    public const string Model = "Predator PT314-51s";
    public const string ShortModel = "PT314-51s";
    public const string BoardProduct = "Clubman_TLM";
    public const string EcProjectCode = "GH47H";
    public const string VerifiedBiosVersion = "V1.11";
    public const string LegacyBiosVersion = "V1.10";
    public const string VerifiedEcVersion = "1.08";
    public const string EcSignature = "ene";
    public const string EcSha256 = "f52ee0d4805046df1c9cb2499f00b3f2280460d9569fe16214074341c400e09c";
    public const int EcImageSizeBytes = 131_072;

    public const int MeasuredMaxCpuRpm = 5900;
    public const int MeasuredMaxGpuRpm = 5660;

    /// <summary>ACPI <c>PECM</c>/<c>ECCD</c> SystemMemory base aliasing EC XRAM <c>0xF400..0xFFFF</c>.</summary>
    public const ulong PecmMmioBaseAddress = Phn1672FanReference.PecmMmioBaseAddress;
    public const ushort XramMappedBase = Phn1672FanReference.XramMappedBase;

    // Verified PECM offsets (map linearly to EC XRAM 0xF400 + offset).
    public const ushort PseeOffset = 0x0003;
    public const byte PseeEnableBitMask = 0x10;
    public const ushort C1frOffset = Phn1672FanReference.C1frOffset;
    public const ushort G1frOffset = Phn1672FanReference.G1frOffset;
    public const ushort FanBehaviorGpuOffset = Phn1672FanReference.FanBehaviorGpuOffset;
    public const ushort FanBehaviorCpuOffset = Phn1672FanReference.FanBehaviorCpuOffset;
    public const ushort OpmsOffset = Phn1672FanReference.OpmsOffset;
    public const ushort CpufOffset = Phn1672FanReference.CpufOffset;
    public const ushort GpufOffset = Phn1672FanReference.GpufOffset;
    public const ushort FtblOffset = Phn1672FanReference.FtblOffset;
    public const ushort EccdMailboxOffset = Phn1672FanReference.EccdMailboxOffset;

    // EC 0xF421 (GPU) and 0xF422 (CPU) behavior masks.
    public const byte GpuBehaviorMask = 0x30;
    public const byte GpuBehaviorAuto = 0x10;
    public const byte GpuBehaviorMax = 0x20;
    public const byte GpuBehaviorCustomBoost = 0x30;

    public const byte CpuBehaviorMask = 0x0C;
    public const byte CpuBehaviorAuto = 0x04;
    public const byte CpuBehaviorMax = 0x08;
    public const byte CpuBehaviorCustomBoost = 0x0C;

    // Immutable ROM fan table descriptors (20 x 8-byte descriptors -> 0x583A..0x5D20).
    public const ushort RomDescriptorTableAddress = 0x5D5C;
    public const int RomDescriptorCount = 20;
    public const int RomDescriptorBytes = 8;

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
               trimmed.Equals(EcProjectCode, StringComparison.OrdinalIgnoreCase);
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
        Phn1672FanReference.MmioToXramAddress(mmioOffset);

    public static ulong XramToMmioAddress(ushort mmioOffset) =>
        Phn1672FanReference.XramToMmioAddress(mmioOffset);

    public static string BuildDiagnosticReason(FanReferenceIdentity? identity)
    {
        if (Matches(identity))
        {
            return $"{Model} ({BoardProduct} / {EcProjectCode} Compal-8051 EC {VerifiedEcVersion}): " +
                   "thermal fan tables are immutable ROM-only tables (0x5D5C -> 0x583A..0x5D20) with unwired FTBL (0xF45C); " +
                   "Auto/Max WMI only (percentage-boost Custom gated)";
        }

        string ecLabel = string.IsNullOrWhiteSpace(identity?.EcVersion)
            ? "unknown"
            : identity.EcVersion.Trim();
        return $"{Model} (unverified EC version '{ecLabel}'; native EC fan tables unavailable — Auto/Max WMI only)";
    }

    /// <summary>
    /// Resolves PT314-51s strictly as unsupported/gated for native EC fan tables while attaching
    /// accurate Compal-8051 diagnostics instead of a generic Quanta fallback message.
    /// </summary>
    public static FanReferenceResolution ResolveGated(FanReferenceIdentity identity) =>
        FanReferenceResolver.Unsupported(identity, BuildDiagnosticReason(identity));
}
