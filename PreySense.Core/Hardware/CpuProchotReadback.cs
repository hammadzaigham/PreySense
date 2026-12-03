namespace PreySense.Core.Hardware;

/// <summary>
/// Read-only Intel TCC/PROCHOT activation temperature from MSR 0x1A2 / 0xCE.
/// Restores the verified decode formerly in <c>CpuProchotController.Read</c> without write/UI surface.
/// Not every CPU encodes a programmable offset; unsupported models return null.
/// </summary>
public static class CpuProchotReadback
{
    public const uint TemperatureTargetMsr = 0x1A2;
    public const uint PlatformInfoMsr = 0xCE;
    public const ulong OffsetMask = 0x3FUL << 24;
    public const ulong LockBit = 1UL << 31;

    public readonly record struct Snapshot(int OffsetCelsius, int TjMaxCelsius, bool Locked)
    {
        /// <summary>Configured PROCHOT/TCC activation temperature (TjMax − offset).</summary>
        public int ActivationTemperatureCelsius => TjMaxCelsius - OffsetCelsius;
    }

    /// <summary>
    /// True when IA32_PLATFORM_INFO reports programmable TCC activation offset support (bit 30).
    /// </summary>
    public static bool SupportsProgrammableOffset(ICpuDriverBackend backend)
    {
        if (!backend.IsInitialized) return false;
        return backend.ReadMsr(PlatformInfoMsr, out ulong platform) && (platform & (1UL << 30)) != 0;
    }

    /// <summary>
    /// Decodes a verified activation temperature from a raw MSR 0x1A2 value when the encoding is valid.
    /// Bit 30 of 0x1A2 must be clear (same gate as the historical controller).
    /// </summary>
    public static Snapshot? TryDecode(ulong temperatureTargetRaw)
    {
        int tjMax = (int)((temperatureTargetRaw >> 16) & 0xFF);
        int offset = (int)((temperatureTargetRaw & OffsetMask) >> 24);
        if (tjMax is < 40 or > 125) return null;
        if (offset >= tjMax) return null;
        if ((temperatureTargetRaw & (1UL << 30)) != 0) return null;
        return new Snapshot(offset, tjMax, (temperatureTargetRaw & LockBit) != 0);
    }

    public static Snapshot? Read(ICpuDriverBackend backend)
    {
        if (!SupportsProgrammableOffset(backend)) return null;
        if (!backend.ReadMsr(TemperatureTargetMsr, out ulong raw)) return null;
        return TryDecode(raw);
    }
}
