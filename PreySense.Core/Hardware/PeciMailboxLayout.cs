namespace PreySense.Core.Hardware;

/// <summary>
/// Confirmed ZBJ-KQ EC 1.08 PECI WrPkgConfig mailbox field layout (read-only research).
/// Distinguishes verified client-address staging from the still-open PCS index question.
/// </summary>
public static class PeciMailboxLayout
{
    public const ushort StagingBase = 0x0756;
    public const ushort MailboxBase = 0x0761;
    public const ushort MailboxClientOrIndex = 0x0763;
    public const ushort StagingClientAddress = 0x075B;
    public const ushort StagingIndexCandidate = 0x0757;
    public const byte WrPkgConfigCommand = 0xA5;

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
    /// OpenBMC peci-ioctl platform/PSYS service indices remain hypothesis only for this firmware.
    /// </summary>
    public static bool IsOpenBmcPlatformPsysHypothesisIndex(byte value) => value is 57 or 58 or 59 or 60;
}
