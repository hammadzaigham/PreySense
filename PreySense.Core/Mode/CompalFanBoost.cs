using PreySense.Core.Hardware;

namespace PreySense.Mode;

/// <summary>PECM headroom above immutable ROM policy. No PWM, PSEE or behavior writes.</summary>
public sealed class CompalFanBoost(IDirectEcFanBoostWmiAdapter wmi)
{
    private const ulong Base = ClubmanFanReference.PecmMmioBaseAddress;
    private const ulong Cpu = Base + ClubmanFanReference.CpufOffset;
    private const ulong Gpu = Base + ClubmanFanReference.GpufOffset;
    private volatile PreySenseDriverBackend? _device;
    private bool? _variant08;

    public CompalFanCurve? GetCurve(byte mode) => !IsAvailable ? null :
        _variant08 is bool variant ? CompalFanCurve.ForNeo(mode, variant) : CompalFanCurve.ForClubman(mode);

    public bool IsAvailable => _device is { IsInitialized: true } device &&
        ReferenceEquals(device, CpuDriverRuntime.InitializedBackend);

    public bool TryQualify(PreySenseDriverBackend? device)
    {
        _device = null;
        var identity = wmi.GetSystemIdentity();
        if (!FanHardwareProfileRegistry.SupportsRomBoost(identity) ||
            device is not { IsInitialized: true } ||
            !AcerEramRegion.TryReadRegionBaseFromDsdt("PECM"u8, out ulong address) || address != Base ||
            !device.ReadPhysicalByte(Cpu, out byte cpu) || cpu > 100 ||
            !device.ReadPhysicalByte(Gpu, out byte gpu) || gpu > 100 ||
            !device.ReadPhysicalByte(Base + ClubmanFanReference.FanBehaviorCpuOffset, out byte cpuMode) ||
            !device.ReadPhysicalByte(Base + ClubmanFanReference.FanBehaviorGpuOffset, out byte gpuMode) ||
            (cpuMode & ClubmanFanReference.CpuBehaviorMask) == 0 ||
            (gpuMode & ClubmanFanReference.GpuBehaviorMask) == 0) return false;
        _variant08 = null;
        if (Phn1672FanReference.Matches(identity))
        {
            const ulong selector = Base + (Phn1672FanReference.RomVariantSelectorXram - Phn1672FanReference.XramMappedBase);
            if (!device.ReadPhysicalByte(selector, out byte variant) || variant == 0xFF) return false;
            _variant08 = variant == 0x08;
        }
        _device = device;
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
            (psee & ClubmanFanReference.PseeEnableBitMask) != 0 &&
            memory.ReadPhysicalByte(Base + ClubmanFanReference.FanBehaviorCpuOffset, out byte cpuMode) &&
            (cpuMode & ClubmanFanReference.CpuBehaviorMask) == ClubmanFanReference.CpuBehaviorCustomBoost &&
            memory.ReadPhysicalByte(Base + ClubmanFanReference.FanBehaviorGpuOffset, out byte gpuMode) &&
            (gpuMode & ClubmanFanReference.GpuBehaviorMask) == ClubmanFanReference.GpuBehaviorCustomBoost;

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
