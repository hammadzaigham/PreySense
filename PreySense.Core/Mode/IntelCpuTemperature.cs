using System.Runtime.Intrinsics.X86;

namespace PreySense.Mode;

public static class IntelCpuTemperature
{
    /// <summary>
    /// Degrees below a verified effective thermal limit (PROCHOT/TCC activation) where Software
    /// demand switches to immediate upward raw package tracking.
    /// </summary>
    public const int ImmediateRawOffsetFromLimitC = 5;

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

    /// <summary>Decodes MSR 0x1A2 bits 23:16 (TjMax). Distinct from effective PROCHOT/TCC activation.</summary>
    public static int? DecodeTjMaxCelsius(ulong temperatureTarget)
    {
        int tjMax = (int)((temperatureTarget >> 16) & 0xFF);
        return tjMax is >= 50 and <= 125 ? tjMax : null;
    }

    /// <summary>
    /// Immediate upward raw-tracking ceiling. Keeps the 95°C default and only lowers it when a
    /// verified effective thermal limit (not TjMax alone) requires it.
    /// </summary>
    public static int ResolveImmediateRawTempC(
        int? effectiveThermalLimitC,
        int defaultCeilingC = SoftwareCpuTempFilter.DefaultImmediateRawTempC)
    {
        if (effectiveThermalLimitC is int limit && limit is >= 50 and <= 125)
            return Math.Min(defaultCeilingC, limit - ImmediateRawOffsetFromLimitC);
        return defaultCeilingC;
    }
}
