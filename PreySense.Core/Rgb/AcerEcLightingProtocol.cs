using System;
using System.Buffers.Binary;

namespace PreySense.Rgb;

/// <summary>Pure packet builders recovered from Acer EC lighting controllers. No hardware access.</summary>
public static class AcerEcLightingProtocol
{
    public const ulong LegacyLightbarLedCommand = 0xFFF5000000000010UL;
    public const uint LightbarCapabilityQuery = 0x10;
    public const ulong ClubmanPseePhysicalAddress = 0xFE0B0803UL;
    public const byte ClubmanPseeBitMask = 0x10;

    /// <summary>
    /// Predator PT314-51s (Clubman_TLM) exposes EC register 0x03 bit 4 (<c>PSEE</c> in PECM @ 0xFE0B0800)
    /// and ignores WMI RGB color writes until that flag is set.
    /// </summary>
    public static bool RequiresPseeEcEnable(string? productName, string? boardProduct)
    {
        string model = productName?.Trim() ?? string.Empty;
        if (model.StartsWith("Predator ", StringComparison.OrdinalIgnoreCase))
            model = model["Predator ".Length..].TrimStart();
        string board = boardProduct?.Trim() ?? string.Empty;
        if (string.Equals(model, "PT314-51s", StringComparison.OrdinalIgnoreCase))
            return board.Length == 0 || string.Equals(board, "Clubman_TLM", StringComparison.OrdinalIgnoreCase);
        return model.Length == 0 && string.Equals(board, "Clubman_TLM", StringComparison.OrdinalIgnoreCase);
    }

    // JH63T/JH83T gates the group-1 logo's active RGB triplet on F403.4.
    // Its keyboard and the independent LBST lightbar use different handlers.
    internal static bool RequiresLogoPsee(string? productName, string? boardProduct) =>
        Mode.Phn1672FanReference.IsModel(productName) &&
        !string.IsNullOrWhiteSpace(boardProduct) && Mode.Phn1672FanReference.MatchesBoard(boardProduct);

    /// <summary>
    /// These firmware families share the legacy LBST state contract, which rejects per-side masks.
    /// SMBIOS revisions describe packet width and cannot distinguish the two write protocols.
    /// </summary>
    public static bool UsesLegacyLightbarState(string? productName) =>
        productName?.Contains("PH315-55", StringComparison.OrdinalIgnoreCase) == true ||
        productName?.Contains("PHN16-72", StringComparison.OrdinalIgnoreCase) == true;

    /// <summary>
    /// On Predator PH16-72 and PH18-72, the EC logo (<c>SetGamingLEDColor</c>/<c>SetGamingLEDBehavior</c>)
    /// drives the palmrest/base Predator logo below the keyboard, while the lid cover logo uses Darfon USB.
    /// </summary>
    public static bool IsBaseLogoModel(string? productName) =>
        productName?.Contains("PH16-72", StringComparison.OrdinalIgnoreCase) == true ||
        productName?.Contains("PH18-72", StringComparison.OrdinalIgnoreCase) == true;

    /// <summary>
    /// Encodes the 64-bit <c>SetGamingLEDColor</c> payload (<c>group | R&lt;&lt;8 | G&lt;&lt;16 | B&lt;&lt;24 | brightness&lt;&lt;32 | speed&lt;&lt;40</c>).
    /// </summary>
    public static ulong CreateLogoLedColorPayload(byte red, byte green, byte blue, byte brightness, byte speed = 0, byte group = 1)
    {
        byte clampedBrightness = Math.Clamp(brightness, (byte)0, (byte)100);
        return group
            | ((ulong)red << 8)
            | ((ulong)green << 16)
            | ((ulong)blue << 24)
            | ((ulong)clampedBrightness << 32)
            | ((ulong)speed << 40);
    }

    /// <summary>
    /// Encodes the 64-bit <c>SetGamingLEDBehavior</c> payload (<c>(behavior &lt;&lt; 16) | group</c>):
    /// <c>1</c> = Static, <c>3</c> = Breathing, <c>4</c> = Neon.
    /// </summary>
    public static ulong CreateLogoLedBehaviorPayload(byte behavior, byte group = 1) =>
        group | ((ulong)behavior << 16);

    public static byte[] CreateKeyboardMode(byte mode, byte speed, byte brightness, byte direction, byte red, byte green, byte blue)
        => CreateMode(mode, speed, brightness, direction, red, green, blue, 1);

    public static byte[] CreateLightbarMode(byte mode, byte speed, byte brightness, byte direction, byte red, byte green, byte blue)
        => CreateMode(mode, speed, brightness, direction, red, green, blue, 2);

    public static byte[] CreateKeyboardBrightness(byte brightness) => CreateKeyboardMode(0, 0, brightness, 0, 0, 0, 0);
    public static byte[] CreateLightbarBrightness(byte brightness) => CreateLightbarMode(0, 0, brightness, 0, 0, 0, 0);

    private static byte[] CreateMode(byte mode, byte speed, byte brightness, byte direction, byte red, byte green, byte blue, byte target)
    {
        // AcerECKeyboardController 0x63c0; AcerECLightbarController 0x61e0.
        return [mode, speed, brightness, 0, direction, red, green, blue, 3, target, 0, 0, 0, 0, 0, 0];
    }

    public static ulong CreateKeyboardZoneColor(int zeroBasedZone, byte red, byte green, byte blue)
    {
        ArgumentOutOfRangeException.ThrowIfNegative(zeroBasedZone);
        ArgumentOutOfRangeException.ThrowIfGreaterThan(zeroBasedZone, 3);
        return (1UL << zeroBasedZone) | ((ulong)red << 8) | ((ulong)green << 16) | ((ulong)blue << 24);
    }

    public static object EncodeKeyboardZoneColorPayload(int zeroBasedZone, byte red, byte green, byte blue, bool asUInt32)
    {
        ulong packed = CreateKeyboardZoneColor(zeroBasedZone, red, green, blue);
        return asUInt32 ? (object)checked((uint)packed) : packed;
    }

    /// <param name="sideSelector">Front=1, Left=2, Right=4, Rear=8.</param>
    public static ulong CreateLightbarColor(int sideSelector, int zeroBasedLed, byte red, byte green, byte blue)
    {
        SideIndex(sideSelector);
        ArgumentOutOfRangeException.ThrowIfNegative(zeroBasedLed);
        ArgumentOutOfRangeException.ThrowIfGreaterThan(zeroBasedLed, 7);
        return ((ulong)sideSelector << 32) | (1UL << (40 + zeroBasedLed)) |
               ((ulong)red << 8) | ((ulong)green << 16) | ((ulong)blue << 24);
    }

    public static int GetLedCommandLength(int smbiosMajor, int smbiosMinor)
    {
        ValidateVersion(smbiosMajor, smbiosMinor);
        return Is291OrLater(smbiosMajor, smbiosMinor) ? 16 : smbiosMajor == 2 && smbiosMinor >= 86 ? 12 : 8;
    }

    /// <param name="rgbColors">Packed RGB values, 0x00BBGGRR; zero means off.</param>
    public static byte[] CreateKeyboardLedMask(int smbiosMajor, int smbiosMinor, ReadOnlySpan<uint> rgbColors)
    {
        if (rgbColors.Length > 4) throw new ArgumentOutOfRangeException(nameof(rgbColors));
        var packet = new byte[GetLedCommandLength(smbiosMajor, smbiosMinor)];
        packet[0] = 8;
        for (int i = 0; i < rgbColors.Length; i++)
            if (rgbColors[i] != 0) packet[5] |= (byte)(1 << i);
        return packet;
    }

    /// <summary>Encodes the keyboard zone mask either as the 8/12/16-byte buffer or legacy packed UInt64.</summary>
    public static object EncodeKeyboardLedMaskPayload(int smbiosMajor, int smbiosMinor, ReadOnlySpan<uint> rgbColors, bool asUInt64)
    {
        var packet = CreateKeyboardLedMask(smbiosMajor, smbiosMinor, rgbColors);
        return asUInt64 ? BinaryPrimitives.ReadUInt64LittleEndian(packet.AsSpan(0, 8)) : packet;
    }

    public static object CreateAllZonesEnabledLedMaskPayload(int smbiosMajor, int smbiosMinor, int zoneCount, bool asUInt64)
    {
        ArgumentOutOfRangeException.ThrowIfNegativeOrZero(zoneCount);
        ArgumentOutOfRangeException.ThrowIfGreaterThan(zoneCount, 4);
        Span<uint> enabled = stackalloc uint[zoneCount];
        enabled.Fill(1u);
        return EncodeKeyboardLedMaskPayload(smbiosMajor, smbiosMinor, enabled, asUInt64);
    }

    public static byte[] CreateLightbarLedMask(int smbiosMajor, int smbiosMinor, int sideSelector, ReadOnlySpan<uint> rgbColors)
    {
        int side = SideIndex(sideSelector);
        int length = GetLedCommandLength(smbiosMajor, smbiosMinor);
        int maxLeds = length == 16 ? 8 : 4;
        if (rgbColors.Length > maxLeds) throw new ArgumentOutOfRangeException(nameof(rgbColors));
        var packet = new byte[length];
        if (length == 8)
        {
            BinaryPrimitives.WriteUInt64LittleEndian(packet, LegacyLightbarLedCommand);
            return packet;
        }
        packet[0] = 0x10;
        packet.AsSpan(6, length == 16 ? 8 : 4).Fill(0xFF);
        ushort mask = 0;
        for (int i = 0; i < rgbColors.Length; i++)
            if (rgbColors[i] != 0) mask |= (ushort)(1 << (2 * i));
        if (length == 16) BinaryPrimitives.WriteUInt16LittleEndian(packet.AsSpan(6 + side * 2), mask);
        else packet[6 + side] = (byte)mask;
        return packet;
    }

    /// <summary>Counts present LEDs from GetGamingLED(gmInput=0x10). gmOutput is the raw WMI byte array, excluding gmReturn.</summary>
    public static int DecodeLightbarLedCount(int smbiosMajor, int smbiosMinor, int sideSelector, byte gmReturn, ReadOnlySpan<byte> gmOutput)
    {
        ValidateVersion(smbiosMajor, smbiosMinor);
        int side = SideIndex(sideSelector);
        if (gmReturn != 0) return 0;
        bool extended = Is291OrLater(smbiosMajor, smbiosMinor);
        int offset = 5 + side * (extended ? 2 : 1);
        int width = extended ? 2 : 1;
        if (gmOutput.Length < offset + width) throw new ArgumentException("Truncated GetGamingLED output.", nameof(gmOutput));
        int mask = extended ? BinaryPrimitives.ReadUInt16LittleEndian(gmOutput[offset..]) : gmOutput[offset];
        int count = 0;
        for (int i = 0; i < (extended ? 8 : 4); i++)
            if (((mask >> (2 * i)) & 3) != 3) count++;
        return count;
    }

    private static bool Is291OrLater(int major, int minor) => major > 2 || major == 2 && minor >= 91;
    private static void ValidateVersion(int major, int minor)
    {
        ArgumentOutOfRangeException.ThrowIfNegative(major);
        ArgumentOutOfRangeException.ThrowIfNegative(minor);
    }
    private static int SideIndex(int selector) => selector switch
    {
        1 => 0, 2 => 1, 4 => 2, 8 => 3,
        _ => throw new ArgumentOutOfRangeException(nameof(selector), "Use Front=1, Left=2, Right=4, or Rear=8.")
    };
}
