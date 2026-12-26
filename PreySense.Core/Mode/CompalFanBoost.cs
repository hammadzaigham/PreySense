using PreySense.Core.Hardware;

namespace PreySense.Mode;

/// <summary>PECM headroom above immutable ROM policy. No PWM, PSEE or behavior writes.</summary>
public sealed class CompalFanBoost(IDirectEcFanBoostWmiAdapter wmi)
{
    private const ulong Base = ClubmanFanReference.PecmMmioBaseAddress;
    private const ulong Cpu = Base + ClubmanFanReference.CpufOffset;
    private const ulong Gpu = Base + ClubmanFanReference.GpufOffset;
    private volatile PreySenseDriverBackend? _device;
    internal enum Calibration { Clubman, Neo08, NeoDefault, NeoUnknown }
    private Calibration _calibration;

    public CompalFanCurve? GetCurve(byte mode) => IsAvailable ? CurveFor(mode, _calibration) : null;

    internal static CompalFanCurve? CurveFor(byte mode, Calibration calibration) => calibration switch
    {
        Calibration.Clubman => CompalFanCurve.ForClubman(mode),
        Calibration.Neo08 => CompalFanCurve.ForNeo(mode, true),
        Calibration.NeoDefault => CompalFanCurve.ForNeo(mode, false),
        Calibration.NeoUnknown => CompalFanCurve.ForUnidentifiedNeo(mode),
        _ => null
    };

    public bool IsAvailable => _device is { IsInitialized: true } device &&
        ReferenceEquals(device, CpuDriverRuntime.InitializedBackend);

    public bool TryQualify(PreySenseDriverBackend? device)
    {
        _device = null;
        var identity = wmi.GetSystemIdentity();
        if (!FanHardwareProfileRegistry.SupportsRomBoost(identity)) return false;
        if (device is not { IsInitialized: true })
            return Unavailable("driver unavailable");
        if (!AcerEramRegion.TryReadRegionBaseFromDsdt("PECM"u8, out ulong address) || address != Base)
            return Unavailable("PECM mapping not verified");
        if (!TryReadProfile(device, Phn1672FanReference.Matches(identity), out _calibration, out string reason))
            return Unavailable(reason);
        if (_calibration == Calibration.NeoUnknown)
            AppLogger.Info($"PHN16-72 cooling selector {reason}. Using the higher RPM estimate from both factory profiles.");
        _device = device;
        return true;

        static bool Unavailable(string reason)
        {
            AppLogger.Warn($"Compal software fan curves unavailable: {reason}.");
            return false;
        }
    }

    internal static bool TryReadProfile(IPhysicalMemoryByteAccess memory, bool neo, out Calibration calibration, out string reason)
    {
        calibration = Calibration.Clubman;
        reason = "invalid or unreadable fan requests";
        if (!memory.ReadPhysicalByte(Cpu, out byte cpu) || cpu > 100 ||
            !memory.ReadPhysicalByte(Gpu, out byte gpu) || gpu > 100) return false;

        // Zero mode bits also follow factory policy. Custom ownership is checked
        // after the OEM mode transition, never inferred from the startup mode.
        reason = "unreadable fan behavior";
        if (!memory.ReadPhysicalByte(Base + ClubmanFanReference.FanBehaviorCpuOffset, out byte cpuMode) || cpuMode == 0xFF ||
            !memory.ReadPhysicalByte(Base + ClubmanFanReference.FanBehaviorGpuOffset, out byte gpuMode) || gpuMode == 0xFF)
            return false;
        reason = "empty PECM window";
        if ((cpu | gpu | cpuMode | gpuMode) == 0 &&
            (!memory.ReadPhysicalByte(Base + ClubmanFanReference.PseeOffset, out byte flags) || flags is 0 or 0xFF))
            return false;

        reason = string.Empty;
        if (neo)
        {
            // F750 selects the ROM calibration only. Both variants use the same
            // verified headroom requests and require the same Custom ownership.
            const ulong selector = Base + (Phn1672FanReference.RomVariantSelectorXram - Phn1672FanReference.XramMappedBase);
            bool read = memory.ReadPhysicalByte(selector, out byte variant);
            if (!read || variant == 0xFF)
            {
                calibration = Calibration.NeoUnknown;
                reason = read ? "returned 0xFF" : "read failed";
            }
            else
                calibration = variant == 0x08 ? Calibration.Neo08 : Calibration.NeoDefault;
        }
        return true;
    }

    public bool TrySetBoost(byte cpu, byte gpu)
    {
        if (!IsAvailable || _device is not { } device || !wmi.EnsureCustomFanBehavior()) return false;
        if (!TryUpdate(device, cpu, gpu))
        {
            wmi.InvalidateFanTargets();
            return false;
        }
        wmi.NoteDirectFanSpeeds(cpu, gpu);
        return true;
    }

    internal static bool TryUpdate(IPhysicalMemoryByteAccess memory, byte cpu, byte gpu)
    {
        bool OwnsCustom() =>
            memory.ReadPhysicalByte(Base + ClubmanFanReference.PseeOffset, out byte psee) &&
            psee != 0xFF && (psee & ClubmanFanReference.PseeEnableBitMask) != 0 &&
            memory.ReadPhysicalByte(Base + ClubmanFanReference.FanBehaviorCpuOffset, out byte cpuMode) &&
            cpuMode != 0xFF && (cpuMode & ClubmanFanReference.CpuBehaviorMask) == ClubmanFanReference.CpuBehaviorCustomBoost &&
            memory.ReadPhysicalByte(Base + ClubmanFanReference.FanBehaviorGpuOffset, out byte gpuMode) &&
            gpuMode != 0xFF && (gpuMode & ClubmanFanReference.GpuBehaviorMask) == ClubmanFanReference.GpuBehaviorCustomBoost;

        return FactoryBoostWriter.TryUpdate(memory, Cpu, Gpu, cpu, gpu, OwnsCustom);
    }
}

internal static class FactoryBoostWriter
{
    internal static bool TryUpdate(IPhysicalMemoryByteAccess memory, ulong cpuAddress, ulong gpuAddress,
        byte cpu, byte gpu, Func<bool> ownsCustom)
    {
        if (cpu > 100 || gpu > 100 || !ownsCustom() ||
            !memory.ReadPhysicalByte(cpuAddress, out byte oldCpu) ||
            !memory.ReadPhysicalByte(gpuAddress, out byte oldGpu) || oldCpu > 100 || oldGpu > 100)
            return false;

        // Never stage unverified cached requests. On any partial failure the caller releases
        // Custom to OEM Auto, including when a failed transport may have completed a write.
        bool Update(ulong address, byte previous, byte requested) =>
            previous == requested || (ownsCustom() && memory.WritePhysicalByte(address, requested));

        return Update(cpuAddress, oldCpu, cpu) && Update(gpuAddress, oldGpu, gpu) &&
            memory.ReadPhysicalByte(cpuAddress, out byte actualCpu) && actualCpu == cpu &&
            memory.ReadPhysicalByte(gpuAddress, out byte actualGpu) && actualGpu == gpu && ownsCustom();
    }
}
