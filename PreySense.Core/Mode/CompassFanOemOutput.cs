namespace PreySense.Mode;

/// <summary>Offline model of the PHN16-71 V1.20 ODM fan mailbox payload.</summary>
internal static class CompassFanOemOutput
{
    internal const byte MaxOutput = byte.MaxValue;

    internal static byte EnterCustom(int percent)
    {
        ValidatePercent(percent);
        return (byte)(percent * MaxOutput / 100);
    }

    internal static byte UpdateCustom(int percent, bool gpu)
    {
        ValidatePercent(percent);
        int threshold = gpu ? 24 : 17;
        int floor = gpu ? 61 : 43;
        return (byte)(floor + Math.Max(0, percent - threshold) * MaxOutput / 100);
    }

    private static void ValidatePercent(int percent)
    {
        ArgumentOutOfRangeException.ThrowIfNegative(percent);
        ArgumentOutOfRangeException.ThrowIfGreaterThan(percent, 100);
    }
}
