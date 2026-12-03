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

    /// <summary>
    /// Accepted TjMax / activation window. Rejects misdecoded future-model widths that would
    /// otherwise yield absurd effective limits (for example &lt; 50 °C).
    /// </summary>
    public const int MinThermalCelsius = 50;
    public const int MaxThermalCelsius = 125;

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
    /// Locked (bit 31) does not block decode. MSR 0xCE programmability is irrelevant for reads.
    /// </summary>
    public static Snapshot? TryDecode(ulong temperatureTargetRaw, IntelTccTempMasks masks)
    {
        int tjMax = (int)((temperatureTargetRaw >> 16) & 0xFF);
        if (tjMax is < MinThermalCelsius or > MaxThermalCelsius) return null;

        // Offset field starts at bit 24; masks are at most 0x7F so BIOS lock (bit 31) is never included.
        int offset = masks.SupportsTccOffset
            ? (int)((temperatureTargetRaw >> 24) & masks.TccOffset)
            : 0;
        if (offset < 0 || offset >= tjMax) return null;

        int activation = tjMax - offset;
        if (activation is < MinThermalCelsius or > MaxThermalCelsius) return null;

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
