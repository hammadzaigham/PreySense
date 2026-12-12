using System;
using PreySense.Core.Hardware;

namespace PreySense.Mode;

public interface IDirectEcFanBoostWmiAdapter
{
    bool EnsureCustomFanBehavior();
    bool TryGetLastCustomSpeeds(out int cpuSpeed, out int gpuSpeed);
    void NoteDirectFanSpeeds(int cpuSpeed, int gpuSpeed);
    void InvalidateFanTargets();
    bool SetFanControlCustom(byte cpuSpeed, byte gpuSpeed);
    FanReferenceIdentity GetSystemIdentity();
}

/// <summary>
/// Low-latency Direct EC Boost hot-path controller.
/// Caches hardware capability and verified Predator ERAM base per driver backend instance,
/// verifies Custom ownership at ERAM + 0x64 (e.g. 0xFE800564 on PHN16S-71) via 1 MMIO read
/// with automatic EC2I/WMI fallback, suppresses redundant writes, and recovers cleanly from
/// external OEM Auto/Max takeover.
/// </summary>
public sealed class DirectEcFanBoostController
{
    public const byte CpuBoostEramOffset = 0x49;
    public const byte GpuBoostEramOffset = 0x4A;
    public const byte CustomFlagsEramOffset = 0x64;
    public const ushort CustomFlagsXramAddress = 0x0564;
    public const byte CustomOwnershipMask = 0x30;

    // Quanta BIOS SMM / ERAM cached WMI Custom registers in the 0xFE800000 window (+0x5F0..+0x5F2 from ERAM 0xFE800500),
    // physically verified on ZBJ-KQ and Macan, with matching handlers on Emira V1.53 and Vantage V1.54:
    // 0x05 = Auto, 0x0F = Custom, 0x0A = Max (0x0564 remains 0x71 in Max).
    public const ulong FanModeMirrorEramOffset = 0x5F0UL;
    public const ulong CachedCpuBoostEramOffset = 0x5F1UL;
    public const ulong CachedGpuBoostEramOffset = 0x5F2UL;
    public const byte FanModeMirrorAuto = 0x05;
    public const byte FanModeMirrorCustom = 0x0F;
    public const byte FanModeMirrorMax = 0x0A;

    private readonly object _gate = new();
    private readonly Func<PreySenseDriverBackend?> _backendProvider;
    private readonly IDirectEcFanBoostWmiAdapter _wmi;

    private PreySenseDriverBackend? _cachedBackend;
    private bool? _cachedDirectEcSupport;
    private ulong? _cachedVerifiedEramBase;
    private bool _cachedUsesCachedCustomRegisters;
    private string _activeTransport = "WMI Boost";

    public DirectEcFanBoostController(
        Func<PreySenseDriverBackend?> backendProvider,
        IDirectEcFanBoostWmiAdapter wmi)
    {
        _backendProvider = backendProvider ?? throw new ArgumentNullException(nameof(backendProvider));
        _wmi = wmi ?? throw new ArgumentNullException(nameof(wmi));
    }

    public string ActiveTransport => _activeTransport;

    public ulong? VerifiedEramBase
    {
        get
        {
            lock (_gate)
                return _cachedVerifiedEramBase;
        }
    }

    public bool IsDirectEcBoostSupported
    {
        get
        {
            var backend = _backendProvider();
            if (backend is null || !backend.IsInitialized)
            {
                lock (_gate)
                {
                    _cachedDirectEcSupport = null;
                    _cachedBackend = null;
                    _cachedVerifiedEramBase = null;
                }
                return false;
            }

            lock (_gate)
            {
                if (_cachedDirectEcSupport.HasValue && ReferenceEquals(_cachedBackend, backend))
                    return _cachedDirectEcSupport.Value;

                var identity = _wmi.GetSystemIdentity();
                var profile = FanHardwareProfileRegistry.TryResolve(identity);
                bool zpcLayout = profile?.Family == FanFamilyId.Zpc;
                bool supported = profile?.Capabilities.DirectEcBoostSupported == true &&
                    (zpcLayout
                        // The native table backend and cached request interface qualify independently.
                        ? (profile == FanHardwareProfileRegistry.Zpd || ZpcFanReference.MatchesCachedBoost(identity)) &&
                          backend.TryReadIteEcChipId(out ushort chipId, out _, out _) && chipId == 0x5570
                        : NativeEcFanTableController.IsSupportedHardware(backend, identity, out _));
                ulong? verifiedEramBase = null;
                if (supported &&
                    AcerEramRegion.TryResolveVerified(backend, identity.Model, out ulong eramBase, out _) &&
                    eramBase == AcerEramRegion.Phn16s71Base)
                {
                    verifiedEramBase = eramBase;
                }

                _cachedBackend = backend;
                _cachedDirectEcSupport = verifiedEramBase.HasValue;
                _cachedVerifiedEramBase = verifiedEramBase;
                _cachedUsesCachedCustomRegisters = verifiedEramBase.HasValue;
                return verifiedEramBase.HasValue;
            }
        }
    }

    /// <summary>
    /// Reads EC XRAM 0x0564 Custom fan ownership flags via verified direct ERAM MMIO (1 IOCTL),
    /// falling back to ITE Super I/O EC2I when ERAM base is unverified or the MMIO read fails.
    /// </summary>
    internal static bool TryReadCustomOwnershipFlags(
        PreySenseDriverBackend backend,
        ulong? verifiedEramBase,
        out byte flags,
        out bool usedDirectEram)
    {
        if (verifiedEramBase is ulong eramBase &&
            backend.ReadPhysicalByte(eramBase + CustomFlagsEramOffset, out flags))
        {
            usedDirectEram = true;
            return true;
        }

        usedDirectEram = false;
        return backend.TryReadIteEcXramByteFast(CustomFlagsXramAddress, out flags);
    }

    public bool SetFanSpeeds(byte cpuPercentage, byte gpuPercentage)
    {
        byte cpu = (byte)Math.Clamp((int)cpuPercentage, 0, 100);
        byte gpu = (byte)Math.Clamp((int)gpuPercentage, 0, 100);

        if (IsDirectEcBoostSupported)
        {
            var backend = _backendProvider();
            lock (_gate)
            {
                if (backend is not null && backend.IsInitialized && ReferenceEquals(_cachedBackend, backend) &&
                    _cachedVerifiedEramBase is ulong eramBase)
                {
                    if (_cachedUsesCachedCustomRegisters
                        ? TrySetMacanDirectFanSpeeds(backend, eramBase, cpu, gpu)
                        : TrySetZbjDirectFanSpeeds(backend, eramBase, cpu, gpu))
                    {
                        _activeTransport = "Direct EC Boost (ERAM)";
                        return true;
                    }

                    // Direct EC path failed or firmware exited Custom bits; invalidate cached WMI state before fallback.
                    _wmi.InvalidateFanTargets();
                }
            }
        }

        _activeTransport = "WMI Boost";
        return _wmi.SetFanControlCustom(cpu, gpu);
    }

    private bool TrySetZbjDirectFanSpeeds(PreySenseDriverBackend backend, ulong eramBase, byte cpu, byte gpu)
    {
        bool wasAlreadyCustom = _wmi.TryGetLastCustomSpeeds(out int lastCpu, out int lastGpu);
        bool entered = wasAlreadyCustom || _wmi.EnsureCustomFanBehavior();
        if (!entered || !TryReadCustomOwnershipFlags(backend, eramBase, out byte flags, out _))
            return false;

        if ((flags & CustomOwnershipMask) != CustomOwnershipMask && wasAlreadyCustom)
        {
            // External OEM Auto/Max takeover cleared 0x0564 bits 4/5 while cached WMI state said Custom.
            // Re-initialize Custom once via WMI and re-verify before falling back to full WMI SetFanSpeed.
            _wmi.InvalidateFanTargets();
            wasAlreadyCustom = false;
            lastCpu = -1;
            lastGpu = -1;
            entered = _wmi.EnsureCustomFanBehavior()
                && TryReadCustomOwnershipFlags(backend, eramBase, out flags, out _);
        }

        if (!entered || (flags & CustomOwnershipMask) != CustomOwnershipMask)
            return false;

        if (wasAlreadyCustom && lastCpu == cpu && lastGpu == gpu)
            return true;

        bool writeCpu = !wasAlreadyCustom || lastCpu != cpu;
        bool writeGpu = !wasAlreadyCustom || lastGpu != gpu;
        bool cpuOk = !writeCpu || backend.WritePhysicalByte(eramBase + CpuBoostEramOffset, cpu);
        bool gpuOk = !writeGpu || backend.WritePhysicalByte(eramBase + GpuBoostEramOffset, gpu);
        if (!cpuOk || !gpuOk)
            return false;

        // Verify applied EFN bytes before recording success. A failed read or mismatch
        // takes the existing invalidation/WMI fallback path, not the direct-success path.
        if (writeCpu && (!backend.ReadPhysicalByte(eramBase + CpuBoostEramOffset, out byte rbCpu) || rbCpu != cpu))
            return false;
        if (writeGpu && (!backend.ReadPhysicalByte(eramBase + GpuBoostEramOffset, out byte rbGpu) || rbGpu != gpu))
            return false;

        _wmi.NoteDirectFanSpeeds(cpu, gpu);
        return true;
    }

    private bool TrySetMacanDirectFanSpeeds(PreySenseDriverBackend backend, ulong eramBase, byte cpu, byte gpu)
    {
        bool wasAlreadyCustom = _wmi.TryGetLastCustomSpeeds(out int lastCpu, out int lastGpu);
        if (!wasAlreadyCustom)
            return TryActivateMacanCustom(backend, eramBase, cpu, gpu);

        if (!TryReadMacanCustomOwnership(backend, eramBase, out bool isCustom, out byte modeMirror))
            return false;

        if (!isCustom)
        {
            // External OEM Auto/Max takeover cleared 0x0564 bits 4/5 or changed 0x0AF0 from 0x0F.
            _wmi.InvalidateFanTargets();
            return TryActivateMacanCustom(backend, eramBase, cpu, gpu, modeMirror);
        }

        if (lastCpu == cpu && lastGpu == gpu)
            return true;

        bool writeCpu = lastCpu != cpu;
        bool writeGpu = lastGpu != gpu;
        return TryWriteAndVerifyMacanRequests(backend, eramBase, cpu, gpu, writeCpu, writeGpu);
    }

    private bool TryActivateMacanCustom(
        PreySenseDriverBackend backend,
        ulong eramBase,
        byte cpu,
        byte gpu,
        byte? knownModeMirror = null)
    {
        byte modeMirror;
        if (knownModeMirror is byte mirror)
        {
            modeMirror = mirror;
        }
        else if (!backend.ReadPhysicalByte(eramBase + FanModeMirrorEramOffset, out modeMirror))
        {
            return false;
        }

        // SetGamingFanBehavior loads cached 0x0AF1/0x0AF2 when entering Custom from Auto (0x0AF0 == 0x05).
        bool stagedFromAuto = modeMirror == FanModeMirrorAuto &&
            backend.WritePhysicalByte(eramBase + CachedCpuBoostEramOffset, cpu) &&
            backend.WritePhysicalByte(eramBase + CachedGpuBoostEramOffset, gpu);

        if (!_wmi.EnsureCustomFanBehavior())
            return false;

        if (!TryReadMacanCustomOwnership(backend, eramBase, out bool isCustom, out _) || !isCustom)
            return false;

        if (stagedFromAuto &&
            backend.ReadPhysicalByte(eramBase + CpuBoostEramOffset, out byte appliedCpu) &&
            backend.ReadPhysicalByte(eramBase + GpuBoostEramOffset, out byte appliedGpu) &&
            appliedCpu == cpu && appliedGpu == gpu)
        {
            _wmi.NoteDirectFanSpeeds(cpu, gpu);
            return true;
        }

        return TryWriteAndVerifyMacanRequests(backend, eramBase, cpu, gpu, writeCpu: true, writeGpu: true);
    }

    private bool TryWriteAndVerifyMacanRequests(
        PreySenseDriverBackend backend,
        ulong eramBase,
        byte cpu,
        byte gpu,
        bool writeCpu,
        bool writeGpu)
    {
        // Write cached requests (0x0AF1/0x0AF2) first so a firmware reload applies the same values,
        // then write applied EFN1/EFN2 (0x0549/0x054A) and read them back to verify.
        if (writeCpu && !backend.WritePhysicalByte(eramBase + CachedCpuBoostEramOffset, cpu))
            return false;
        if (writeGpu && !backend.WritePhysicalByte(eramBase + CachedGpuBoostEramOffset, gpu))
            return false;

        if (writeCpu && !backend.WritePhysicalByte(eramBase + CpuBoostEramOffset, cpu))
            return false;
        if (writeGpu && !backend.WritePhysicalByte(eramBase + GpuBoostEramOffset, gpu))
            return false;

        if (writeCpu && (!backend.ReadPhysicalByte(eramBase + CpuBoostEramOffset, out byte rbCpu) || rbCpu != cpu))
            return false;
        if (writeGpu && (!backend.ReadPhysicalByte(eramBase + GpuBoostEramOffset, out byte rbGpu) || rbGpu != gpu))
            return false;

        _wmi.NoteDirectFanSpeeds(cpu, gpu);
        return true;
    }

    private static bool TryReadMacanCustomOwnership(
        PreySenseDriverBackend backend,
        ulong eramBase,
        out bool isCustom,
        out byte modeMirror)
    {
        isCustom = false;
        modeMirror = 0;
        if (!TryReadCustomOwnershipFlags(backend, eramBase, out byte flags, out _))
            return false;
        if (!backend.ReadPhysicalByte(eramBase + FanModeMirrorEramOffset, out modeMirror))
            return false;

        isCustom = (flags & CustomOwnershipMask) == CustomOwnershipMask && modeMirror == FanModeMirrorCustom;
        return true;
    }
}
