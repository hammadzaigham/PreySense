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

    private readonly object _gate = new();
    private readonly Func<PreySenseDriverBackend?> _backendProvider;
    private readonly IDirectEcFanBoostWmiAdapter _wmi;

    private PreySenseDriverBackend? _cachedBackend;
    private bool? _cachedDirectEcSupport;
    private ulong? _cachedVerifiedEramBase;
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
                bool supported = FanHardwareCapabilities.TryGetVerified(identity)?.DirectEcBoostSupported == true &&
                    NativeEcFanTableController.IsSupportedHardware(backend, identity, out _);
                ulong? verifiedEramBase = null;
                if (supported &&
                    EcDiagnosticsReader.TryResolveVerifiedPredatorEramBase(backend, identity.Model, out ulong eramBase, out _) &&
                    eramBase == EcDiagnosticsReader.Phn16s71EramBase)
                {
                    verifiedEramBase = eramBase;
                }

                _cachedBackend = backend;
                _cachedDirectEcSupport = verifiedEramBase.HasValue;
                _cachedVerifiedEramBase = verifiedEramBase;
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
                    bool wasAlreadyCustom = _wmi.TryGetLastCustomSpeeds(out int lastCpu, out int lastGpu);
                    bool entered = wasAlreadyCustom || _wmi.EnsureCustomFanBehavior();
                    if (entered && TryReadCustomOwnershipFlags(backend, eramBase, out byte flags, out _))
                    {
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

                        if (entered && (flags & CustomOwnershipMask) == CustomOwnershipMask)
                        {
                            if (wasAlreadyCustom && lastCpu == cpu && lastGpu == gpu)
                            {
                                _activeTransport = "Direct EC Boost (ERAM)";
                                return true;
                            }

                            bool cpuOk = (wasAlreadyCustom && lastCpu == cpu)
                                || backend.WritePhysicalByte(eramBase + CpuBoostEramOffset, cpu);
                            bool gpuOk = (wasAlreadyCustom && lastGpu == gpu)
                                || backend.WritePhysicalByte(eramBase + GpuBoostEramOffset, gpu);
                            if (cpuOk && gpuOk)
                            {
                                _wmi.NoteDirectFanSpeeds(cpu, gpu);
                                _activeTransport = "Direct EC Boost (ERAM)";
                                return true;
                            }
                        }
                    }

                    // Direct EC path failed or firmware exited Custom bits; invalidate cached WMI state before fallback.
                    _wmi.InvalidateFanTargets();
                }
            }
        }

        _activeTransport = "WMI Boost";
        return _wmi.SetFanControlCustom(cpu, gpu);
    }
}
