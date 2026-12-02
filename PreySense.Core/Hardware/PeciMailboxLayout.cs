namespace PreySense.Core.Hardware;

/// <summary>
/// Confirmed ZBJ-KQ EC 1.08 PECI WrPkgConfig mailbox field layout (read-only research).
/// Distinguishes verified client-address staging, long-path routing bytes, and still-open PCS questions.
/// </summary>
public static class PeciMailboxLayout
{
    public const ushort StagingBase = 0x0756;
    public const ushort MailboxBase = 0x0761;
    public const ushort MailboxClientOrIndex = 0x0763;
    public const ushort StagingClientAddress = 0x075B;
    public const ushort StagingIndexCandidate = 0x0757;
    public const ushort StagingCommand = 0x0754;
    public const ushort StagingDescriptorIndex = 0x0755;
    public const ushort RedirectIndexScratch = 0x08B2;
    public const byte WrPkgConfigCommand = 0xA5;
    public const byte LongPathIamsrRouteCode = 0x01;
    public const byte LongPathRedirectSentinel = 0x9E;
    public const ushort PlatformPowerLimitMsr = 0x65C;

    /// <summary>Code-space descriptor table used by MOVC loaders that fill 0x0756/0x0757 (banked).</summary>
    public const ushort DescriptorTableBase = 0x8300;
    public const byte DescriptorTableStride = 15;
    public const byte DescriptorField0757Offset = 0x14;

    /// <summary>PECI client addresses written as immediates into XRAM 0x075B on this EC image.</summary>
    public static bool IsConfirmedPeciClientAddress(byte value) => value switch
    {
        0xA0 or 0xA1 or 0xA2 or 0xB0 or 0xB1 or 0xB2 => true,
        _ => false
    };

    /// <summary>
    /// Short mailbox path copies <see cref="StagingClientAddress"/> → <see cref="MailboxClientOrIndex"/>.
    /// When that path runs, 0x0763 is a PECI client address — not an OpenBMC PCS service index.
    /// </summary>
    public static bool TryExplainShortPathMailboxByte(byte mailbox0763, out string meaning)
    {
        if (IsConfirmedPeciClientAddress(mailbox0763))
        {
            meaning = $"PECI client address 0x{mailbox0763:X2} (short path copy of XRAM[0x075B])";
            return true;
        }

        meaning = "Unknown / not a confirmed PECI client address on this image";
        return false;
    }

    /// <summary>
    /// Long WrPkgConfig path (when XRAM[0x0754] == 0xA5) copies:
    /// 0x0756→0x0762, 0x0757→0x0763, 0x0758→0x0764, 0x0759→0x0765, 0x075A→0x0766, 0x075B→0x0767.
    /// </summary>
    public static bool IsLongWrPkgConfigCommand(byte staging0754) => staging0754 == WrPkgConfigCommand;

    /// <summary>
    /// Explains verified semantics of XRAM[0x0757] / long-path mailbox 0x0763.
    /// OpenBMC PSYS indices 57–60 are not present in the primary 0x8300 descriptor field and remain hypothesis only.
    /// </summary>
    public static bool TryExplainLongPathStagingByte(byte staging0757, out string meaning)
    {
        switch (staging0757)
        {
            case LongPathIamsrRouteCode:
                meaning =
                    "Descriptor route 0x01 → IAMSR-style path targeting MSR 0x65C (PLATFORM_POWER_LIMIT); " +
                    "table entries embed 00 5C beside this code";
                return true;
            case LongPathRedirectSentinel:
                meaning =
                    "Redirect sentinel 0x9E → replace with XRAM[0x08B2] before use";
                return true;
            default:
                if (IsOpenBmcPlatformPsysHypothesisIndex(staging0757))
                {
                    meaning =
                        $"Value 0x{staging0757:X2} matches OpenBMC PSYS index hypothesis only — " +
                        "not observed in primary ZBJ-KQ descriptor field at 0x8300+0x14";
                    return false;
                }

                meaning =
                    $"Long-path routing/service byte 0x{staging0757:X2} " +
                    "(copied to mailbox 0x0763 on WrPkgConfig); not a confirmed OpenBMC PSYS index on this image";
                return false;
        }
    }

    /// <summary>
    /// OpenBMC peci-ioctl platform/PSYS service indices remain hypothesis only for this firmware.
    /// The primary MOVC descriptor field that fills 0x0757 is dominated by 0x16/0x12 and never stores 57–60.
    /// </summary>
    public static bool IsOpenBmcPlatformPsysHypothesisIndex(byte value) => value is 57 or 58 or 59 or 60;
}
