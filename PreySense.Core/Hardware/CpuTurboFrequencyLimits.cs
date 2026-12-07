namespace PreySense.Core.Hardware;

public readonly record struct CpuTurboFrequencyLimits(int? PerformanceMhz, int? EfficiencyMhz)
{
    public static CpuTurboFrequencyLimits Read(ICpuDriverBackend? backend, bool isHybrid)
    {
        if (backend is not { IsInitialized: true } ||
            !IntelTccTempMasks.TryGetIntelFamilyModel(out int family, out int model) ||
            family != 6 || model is not (0x97 or 0x9A or 0xB7 or 0xBA or 0xBF or 0xAA or 0xAC or 0xC5 or 0xC6))
            return default;

        // Intel SDM Vol. 4: primary and secondary one-core turbo ratio at bits 7:0.
        // These client families use nominal 100 MHz ratio steps.
        return new(ReadLimit(backend, 0x1AD), isHybrid ? ReadLimit(backend, 0x650) : null);
    }

    private static int? ReadLimit(ICpuDriverBackend backend, uint register)
    {
        if (!backend.ReadMsr(register, out ulong value))
            return null;
        int ratio = (byte)value;
        return ratio is > 0 and <= 100 ? ratio * 100 : null;
    }
}
