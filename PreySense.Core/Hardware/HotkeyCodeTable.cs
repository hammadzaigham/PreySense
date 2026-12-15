namespace PreySense.Core.Hardware;

/// <summary>
/// Shared scan-code, HID payload, and ACPI/WMI hotkey code tables used across
/// <c>KeyboardHook</c>, <see cref="HidModeKeyWatcher"/>, and <see cref="TurboKeyWatcher"/>.
/// </summary>
public static class HotkeyCodeTable
{
    public const uint PredatorScanCode = 0x75;
    public const uint ModeKeyScanCode = 0x85;
    public const uint CopilotScanCode = 0x6E;

    public const byte AcpiModeKeyCategory = 0x07;
    public const byte AcpiTurboKeyId = 0x04;
    public const byte AcpiModeKeyId = 0x05;

    public static bool IsBrightnessDownCode(uint code) => code is
        0x11 or 0x1A or 0x44 or 0x57 or 0x78 or 0x7A or 0x7D or 0x8B or 0xC5;

    public static bool IsBrightnessUpCode(uint code) => code is
        0x12 or 0x1B or 0x45 or 0x58 or 0x07 or 0x79 or 0x7C or 0x8C or 0xC4;

    public static bool TryGetBrightnessDelta(uint code, out int delta)
    {
        if (IsBrightnessDownCode(code))
        {
            delta = -1;
            return true;
        }
        if (IsBrightnessUpCode(code))
        {
            delta = 1;
            return true;
        }
        delta = 0;
        return false;
    }

    public static bool IsKnownBrightnessScanCode(uint scanCode) =>
        scanCode is 0x02 or 0x84 || IsBrightnessDownCode(scanCode) || IsBrightnessUpCode(scanCode);

    public static bool IsChassisModeScanCode(uint scanCode) =>
        scanCode != CopilotScanCode
        && scanCode != PredatorScanCode
        && !IsKnownBrightnessScanCode(scanCode)
        && scanCode is ModeKeyScanCode or 0x6A or 0x6B or 0x7E;

    public static bool IsAcpiBrightnessEvent(byte category, byte subEventId, ushort param)
    {
        if (IsAcpiBrightnessCode(subEventId))
            return true;

        if (category == 0x01 && subEventId is 0x11 or 0x12 or 0x02 or 0x1A or 0x1B or 0x44 or 0x45 or 0x57 or 0x58)
            return true;

        if (IsAcpiBrightnessCode(param))
            return true;

        return false;
    }

    private static bool IsAcpiBrightnessCode(uint code) =>
        code != 0x07 && (code is 0x02 or 0x84 || IsBrightnessDownCode(code) || IsBrightnessUpCode(code));

    public static bool IsAcpiModeKeyEvent(byte category, byte subEventId, ushort param)
    {
        if (IsAcpiBrightnessEvent(category, subEventId, param))
            return false;

        if (category == AcpiModeKeyCategory &&
            (subEventId is AcpiModeKeyId or AcpiTurboKeyId || param == AcpiModeKeyId))
            return true;

        if (category == AcpiModeKeyCategory && subEventId == 0 && param == 0)
            return true;

        if (category == AcpiModeKeyId && subEventId <= 1)
            return true;

        if (subEventId == AcpiModeKeyId && category is 0 or 1)
            return true;

        if (category == 0x03 && (subEventId == 0x01 || param == AcpiModeKeyCategory))
            return true;

        return false;
    }
}
