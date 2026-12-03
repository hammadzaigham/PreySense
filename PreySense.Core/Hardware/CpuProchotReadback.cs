namespace PreySense.Core.Hardware;

/// <summary>
/// Read-only Intel TCC activation temperature from MSR 0x1A2.
/// Uses model-specific field masks from <see cref="IntelTccTempMasks"/> (Linux intel_tcc.c /
/// Intel SDM — not a universal bits 29:24 assumption). PROCHOT tuning writes are not offered.
/// BIOS-locked registers remain readable (lock only blocks writes).
/// </summary>
public static class CpuProchotReadback
{
    public const uint TemperatureTargetMsr = 0x1A2;
    public const ulong LockBit = 1UL << 31;

    public readonly record struct Snapshot(
        int OffsetCelsius,
        int TjMaxCelsius,
        bool Locked,
        uint TccOffsetMask)
    {
        /// <summary>Effective TCC activation temperature (TjMax − offset), °C.</summary>
        public int ActivationTemperatureCelsius => TjMaxCelsius - OffsetCelsius;
    }

    /// <summary>
    /// Decodes TjMax and TCC offset using <paramref name="masks"/>.
    /// When <see cref="IntelTccTempMasks.TccOffset"/> is 0, offset is treated as 0 (activation = TjMax).
    /// Locked (bit 31) does not block decode.
    /// </summary>
    public static Snapshot? TryDecode(ulong temperatureTargetRaw, IntelTccTempMasks masks)
    {
        int tjMax = (int)((temperatureTargetRaw >> 16) & 0xFF);
        if (tjMax is < 40 or > 125) return null;

        int offset = masks.SupportsTccOffset
            ? (int)((temperatureTargetRaw >> 24) & masks.TccOffset)
            : 0;
        if (offset < 0 || offset >= tjMax) return null;

        return new Snapshot(
            offset,
            tjMax,
            (temperatureTargetRaw & LockBit) != 0,
            masks.TccOffset);
    }

    public static Snapshot? TryDecode(ulong temperatureTargetRaw) =>
        TryDecode(temperatureTargetRaw, IntelTccTempMasks.ResolveForCurrentCpu());

    /// <summary>Read-only MSR 0x1A2 snapshot for the current CPU. Never writes.</summary>
    public static Snapshot? Read(ICpuDriverBackend backend, IntelTccTempMasks? masks = null)
    {
        if (!backend.IsInitialized) return null;
        if (!backend.ReadMsr(TemperatureTargetMsr, out ulong raw)) return null;
        return TryDecode(raw, masks ?? IntelTccTempMasks.ResolveForCurrentCpu());
    }
}
