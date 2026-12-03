using System.Runtime.Intrinsics.X86;

namespace PreySense.Mode;

public static class IntelCpuTemperature
{
    /// <summary>
    /// Degrees below verified TjMax (effective TCC without a qualified TCC Offset decode)
    /// where Software demand switches to immediate raw package temperature.
    /// </summary>
    public const int ImmediateRawOffsetFromLimitC = 5;

    /// <summary>
    /// Degrees below verified TjMax where rise smoothing accelerates toward the loaded tau.
    /// </summary>
    public const int AccelerateOffsetFromLimitC = 12;

    public static bool IsSupportedCpu()
    {
        if (!X86Base.IsSupported) return false;
        var vendor = X86Base.CpuId(0, 0);
        if (vendor.Ebx != 0x756E6547 || vendor.Edx != 0x49656E69 || vendor.Ecx != 0x6C65746E || vendor.Eax < 6) return false;
        return (X86Base.CpuId(6, 0).Eax & (1 << 6)) != 0;
    }

    public static int? DecodePackageTemperature(ulong target, ulong thermalStatus)
    {
        if ((thermalStatus & (1UL << 31)) == 0) return null;
        int? tjMax = DecodeTjMaxCelsius(target);
        if (tjMax is not int limit) return null;
        int distance = (int)((thermalStatus >> 16) & 0x7F);
        int temperature = limit - distance;
        return temperature is > 0 and <= 125 ? temperature : null;
    }

    /// <summary>Decodes MSR 0x1A2 bits 23:16 (TjMax). Does not apply model-specific TCC Offset.</summary>
    public static int? DecodeTjMaxCelsius(ulong temperatureTarget)
    {
        int tjMax = (int)((temperatureTarget >> 16) & 0xFF);
        return tjMax is >= 50 and <= 125 ? tjMax : null;
    }

    /// <summary>
    /// Immediate raw-tracking ceiling for Software smoothing. Keeps the 95°C default and only
    /// lowers it when a verified TjMax implies a nearer effective TCC (never raises above 95°C
    /// merely because TjMax is higher).
    /// </summary>
    public static int ResolveImmediateRawTempC(
        int? effectiveThermalLimitC,
        int defaultCeilingC = SoftwareCpuTempFilter.DefaultImmediateRawTempC)
    {
        if (effectiveThermalLimitC is int limit && limit is >= 50 and <= 125)
            return Math.Min(defaultCeilingC, limit - ImmediateRawOffsetFromLimitC);
        return defaultCeilingC;
    }

    /// <summary>Temperature at which rise tau accelerates; always strictly below the immediate raw ceiling.</summary>
    public static int ResolveAccelerateTempC(int immediateRawTempC, int? effectiveThermalLimitC)
    {
        int upper = Math.Max(1, immediateRawTempC - 1);
        if (effectiveThermalLimitC is int limit && limit is >= 50 and <= 125)
            return Math.Clamp(limit - AccelerateOffsetFromLimitC, 50, upper);

        int fromDefault = immediateRawTempC - (AccelerateOffsetFromLimitC - ImmediateRawOffsetFromLimitC);
        return Math.Clamp(fromDefault, SoftwareCpuTempFilter.ElevatedTempC, upper);
    }
}
