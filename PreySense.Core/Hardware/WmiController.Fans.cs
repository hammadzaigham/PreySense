using System.Management;
using System.Text.RegularExpressions;
using PreySense.Core.Services;
using PreySense.Mode;

namespace PreySense.Helpers;

public partial class WmiController : IDirectEcFanBoostWmiAdapter
{
    private FanReferenceIdentity? _cachedSystemIdentity;
    private bool? _cachedCoolBoostSupported;
    private bool? _cachedNativeFanTableSupported;
    private long _wmiFanSpeedCallCount;
    private long _directEcBoostCallCount;

    public long WmiFanSpeedCallCount => System.Threading.Interlocked.Read(ref _wmiFanSpeedCallCount);
    public long DirectEcBoostCallCount => System.Threading.Interlocked.Read(ref _directEcBoostCallCount);

    private bool? _wmiFanBoostSupported;

    internal bool BothFansReadBackAuto()
    {
        var cpu = SendCommand("GetGamingFanBehavior", 1);
        var gpu = SendCommand("GetGamingFanBehavior", 8);
        return cpu.success && gpu.success && ((cpu.output >> 8) & 3) == 1 && ((gpu.output >> 14) & 3) == 1;
    }

    public bool IsWmiFanBoostSupported
    {
        get
        {
            lock (_lock)
            {
                if (_wmiFanBoostSupported is bool cached) return cached;
                try
                {
                    var instance = GetWmiObject();
                    if (instance is null) return false;
                    using var speed = instance.GetMethodParameters(AcerWmi.GamingMethods.SetFanSpeed);
                    using var behavior = instance.GetMethodParameters(AcerWmi.GamingMethods.SetFanBehavior);
                    return (_wmiFanBoostSupported = speed is not null && behavior is not null).Value;
                }
                catch (ManagementException) { return false; }
                catch (System.Runtime.InteropServices.COMException) { return false; }
            }
        }
    }

    public bool SetFanBehavior(byte mode)
    {
        ulong value = mode switch
        {
            0 => 0x410009ul,
            1 => 0x820009ul,
            2 => 0xC30009ul,
            _ => 0x410009ul
        };
        return SendCommand(AcerWmi.GamingMethods.SetFanBehavior, value).success;
    }

    public void InvalidateFanTargets()
    {
        lock (_lock) { _lastSetFanMode = -1; }
    }

    public bool SetCpuFanSpeed(int percent) => SetFanDuty(1, percent);
    public bool SetGpuFanSpeed(int percent) => SetFanDuty(4, percent);

    private bool SetFanDuty(int fan, int percent)
    {
        System.Threading.Interlocked.Increment(ref _wmiFanSpeedCallCount);
        int duty = EcFanPolicy.ClampDuty(percent);
        ulong payload = (ulong)(((duty * 25600) / 100) & 0xFF00) + (uint)fan;
        return SendCommand(AcerWmi.GamingMethods.SetFanSpeed, payload).success;
    }

    public bool EnsureCustomFanBehavior()
    {
        lock (_lock)
        {
            if (_lastSetFanMode == 2)
                return true;
            if (!SetFanBehavior(2))
                return false;
            _lastSetFanMode = 2;
            _lastSetCpuSpeed = -1;
            _lastSetGpuSpeed = -1;
            return true;
        }
    }

    public bool TryGetLastCustomSpeeds(out int cpuSpeed, out int gpuSpeed)
    {
        lock (_lock)
        {
            cpuSpeed = _lastSetCpuSpeed;
            gpuSpeed = _lastSetGpuSpeed;
            return _lastSetFanMode == 2;
        }
    }

    public void NoteDirectFanSpeeds(int cpuSpeed, int gpuSpeed)
    {
        System.Threading.Interlocked.Increment(ref _directEcBoostCallCount);
        lock (_lock)
        {
            _lastSetFanMode = 2;
            _lastSetCpuSpeed = EcFanPolicy.ClampDuty(cpuSpeed);
            _lastSetGpuSpeed = EcFanPolicy.ClampDuty(gpuSpeed);
        }
    }

    bool IDirectEcFanBoostWmiAdapter.SetFanControlCustom(byte cpuSpeed, byte gpuSpeed) =>
        SetFanControl(2, cpuSpeed, gpuSpeed);

    public bool SetFanControlWmi(int mode, int cpuSpeed = 50, int gpuSpeed = 50)
    {
        lock (_lock)
        {
            cpuSpeed = EcFanPolicy.ClampDuty(cpuSpeed);
            gpuSpeed = EcFanPolicy.ClampDuty(gpuSpeed);
            bool force = mode != _lastSetFanMode;
            if (!force && (mode != 2 || cpuSpeed == _lastSetCpuSpeed && gpuSpeed == _lastSetGpuSpeed))
                return true;
            if (force && !SetFanBehavior((byte)mode)) return false;
            if (mode == 2)
            {
                if ((force || cpuSpeed != _lastSetCpuSpeed) && !SetCpuFanSpeed(cpuSpeed)) return false;
                if ((force || gpuSpeed != _lastSetGpuSpeed) && !SetGpuFanSpeed(gpuSpeed)) return false;
            }
            _lastSetFanMode = mode;
            _lastSetCpuSpeed = cpuSpeed;
            _lastSetGpuSpeed = gpuSpeed;
            return true;
        }
    }

    public FanReferenceIdentity GetSystemIdentity()
    {
        if (_cachedSystemIdentity is not null)
            return _cachedSystemIdentity;

        string? model = null;
        string? bios = null;
        string? ec = null;

        try
        {
            using var csSearcher = new ManagementObjectSearcher("root\\CIMV2", "SELECT Model FROM Win32_ComputerSystem");
            foreach (ManagementObject obj in csSearcher.Get())
            {
                using (obj)
                {
                    model = obj["Model"]?.ToString()?.Trim();
                    if (!string.IsNullOrWhiteSpace(model)) break;
                }
            }
        }
        catch { }

        try
        {
            using var biosSearcher = new ManagementObjectSearcher(
                "root\\CIMV2",
                "SELECT SMBIOSBIOSVersion, EmbeddedControllerMajorVersion, EmbeddedControllerMinorVersion FROM Win32_BIOS");
            foreach (ManagementObject obj in biosSearcher.Get())
            {
                using (obj)
                {
                    bios = obj["SMBIOSBIOSVersion"]?.ToString()?.Trim();
                    if (obj["EmbeddedControllerMajorVersion"] is byte major &&
                        obj["EmbeddedControllerMinorVersion"] is byte minor &&
                        major != 0xFF)
                    {
                        ec = $"{major}.{minor:D2}";
                    }
                    break;
                }
            }
        }
        catch { }

        return _cachedSystemIdentity = new FanReferenceIdentity(model, bios, ec);
    }

    public bool ProbeCoolBoostSupport()
    {
        if (_cachedCoolBoostSupported.HasValue)
            return _cachedCoolBoostSupported.Value;

        string? model = GetSystemIdentity().Model;
        if (IsKnownCoolBoostStubModel(model))
            return (_cachedCoolBoostSupported = false).Value;

        ulong? kindOutput = SendApgeCommand(AcerWmi.ApgeMethods.GetFunction, AcerWmi.ApgeFunctions.CoolBoostKindQuery);
        if (!kindOutput.HasValue || (kindOutput.Value & 0xFF) != 0)
            return (_cachedCoolBoostSupported = false).Value;

        byte kind = (byte)((kindOutput.Value >> 16) & 0xFF);
        if (kind != AcerWmi.ApgeFunctions.KindCoolBoost)
            return (_cachedCoolBoostSupported = false).Value;

        ulong? stateOutput = SendApgeCommand(AcerWmi.ApgeMethods.GetFunction, AcerWmi.ApgeFunctions.CoolBoostStateQuery);
        bool supported = stateOutput.HasValue && (stateOutput.Value & 0xFF) == 0;
        _cachedCoolBoostSupported = supported;
        return supported;
    }

    public bool? GetCoolBoostEnabled()
    {
        if (!ProbeCoolBoostSupport())
            return null;

        ulong? output = SendApgeCommand(AcerWmi.ApgeMethods.GetFunction, AcerWmi.ApgeFunctions.CoolBoostStateQuery);
        if (!output.HasValue || (output.Value & 0xFF) != 0)
            return null;

        return ((output.Value >> 8) & 0xFF) == 1;
    }

    public bool SetCoolBoostEnabled(bool enabled)
    {
        if (!ProbeCoolBoostSupport())
            return false;

        ulong payload = enabled
            ? AcerWmi.ApgeFunctions.CoolBoostEnable
            : AcerWmi.ApgeFunctions.CoolBoostDisable;
        ulong? output = SendApgeCommand(AcerWmi.ApgeMethods.SetFunction, payload);
        return output.HasValue && (output.Value & 0xFF) == 0;
    }

    public bool ProbeNativeFanTableSupport()
    {
        if (_cachedNativeFanTableSupported.HasValue)
            return _cachedNativeFanTableSupported.Value;

        // Acer's GetGamingFanTable/SetGamingFanTable only selects discrete preset tables on select
        // NitroSense 3.01 models; no writable custom RPM curve table is confirmed via Acer WMI.
        _cachedNativeFanTableSupported = false;
        return false;
    }

    private static bool IsKnownCoolBoostStubModel(string? model)
    {
        if (string.IsNullOrWhiteSpace(model))
            return false;
        return Regex.IsMatch(
            model,
            @"(?<![A-Za-z0-9])(ANV16-[A-Za-z0-9]+|ANV16S-[A-Za-z0-9]+|ANV15-51|NL16-71G|PHN16-73|PHN16S-71)(?![A-Za-z0-9])",
            RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
    }
}
