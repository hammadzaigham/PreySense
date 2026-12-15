using System.Management;
using System.Text.RegularExpressions;
using PreySense.Core.Hardware;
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

    public bool BothFansReadBackAuto()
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
                for (int attempt = 0; attempt < 2; attempt++)
                {
                    try
                    {
                        var instance = GetWmiObject();
                        if (instance is null) continue;
                        using var speed = instance.GetMethodParameters(AcerWmi.GamingMethods.SetFanSpeed);
                        using var behavior = instance.GetMethodParameters(AcerWmi.GamingMethods.SetFanBehavior);
                        if (speed is null || behavior is null) return false;
                        _wmiFanBoostSupported = true;
                        return true;
                    }
                    catch (ManagementException ex) when (ex.ErrorCode == ManagementStatus.MethodNotImplemented ||
                                                        ex.ErrorCode == ManagementStatus.InvalidMethod)
                    {
                        return false;
                    }
                    catch (Exception ex) when (ex is ManagementException or System.Runtime.InteropServices.COMException)
                    {
                        InvalidateCache();
                        if (attempt == 1)
                            AppLogger.Debug(() => $"WMI fan capability probe failed (0x{ex.HResult:X8}).");
                    }
                }
                return false;
            }
        }
    }

    /// <summary>Collects WMI method metadata and fan telemetry without calling any setter.</summary>
    public void WriteFanCapabilityReport(Stream output)
    {
        var identity = GetSystemIdentity();
        lock (_lock)
        {
            ManagementObject? instance = null;
            object? discoveryError = null;
            try
            {
                instance = DiscoverGamingInstance();
                if (instance is null)
                    discoveryError = new { error = "NoInstance" };
            }
            catch (Exception ex) when (IsWmiDiscoveryError(ex))
            {
                discoveryError = DescribeError(ex);
            }

            var methods = new[] { AcerWmi.GamingMethods.SetFanBehavior, AcerWmi.GamingMethods.SetFanSpeed,
                AcerWmi.GamingMethods.GetSystemInfo }.Select(name => DescribeMethod(instance, name)).ToArray();
            var cpu = ReadRpm(instance, AcerWmi.Sensors.CpuFanRpm);
            var gpu = ReadRpm(instance, AcerWmi.Sensors.GpuFanRpm);
            System.Text.Json.JsonSerializer.Serialize(output, new
            {
                identity.Model, identity.BiosVersion, identity.EcVersion,
                gamingInstancePresent = instance is not null,
                discoveryError,
                methods,
                cpu,
                gpu,
                wmiBoostEligible = IsWmiFanBoostSupported,
            }, new System.Text.Json.JsonSerializerOptions { WriteIndented = true });
        }

        object DescribeMethod(ManagementObject? instance, string name)
        {
            try
            {
                using var parameters = instance?.GetMethodParameters(name);
                return new
                {
                    name,
                    inputs = parameters?.Properties.Cast<PropertyData>()
                        .Where(property => !property.Name.StartsWith("__", StringComparison.Ordinal))
                        .Select(property => new { property.Name, type = property.Type.ToString() }).ToArray()
                };
            }
            catch (Exception ex) when (IsWmiDiscoveryError(ex))
            {
                return new { name, error = DescribeError(ex) };
            }
        }

        object ReadRpm(ManagementObject? instance, ulong sensor)
        {
            ulong selector = 0x0001ul | (sensor << 8);
            string input = $"0x{selector:X4}";
            if (instance is null)
                return new { input, error = "NoInstance" };
            try
            {
                ulong raw = InvokeGamingCommand(instance, AcerWmi.GamingMethods.GetSystemInfo, selector);
                byte status = (byte)(raw & 0xFF);
                int? rpm = status == 0 ? (int)((raw >> 8) & 0xFFFF) : null;
                return new { input, rawResponse = $"0x{raw:X16}", firmwareStatus = $"0x{status:X2}", rpm };
            }
            catch (Exception ex) when (IsWmiDiscoveryError(ex) || ex is InvalidCastException or OverflowException or FormatException)
            {
                return new { input, error = DescribeError(ex) };
            }
        }

        static bool IsWmiDiscoveryError(Exception ex) =>
            ex is ManagementException or System.Runtime.InteropServices.COMException or UnauthorizedAccessException;

        static object DescribeError(Exception ex) => new
        {
            type = ex.GetType().Name,
            hresult = $"0x{ex.HResult:X8}",
            wmiStatus = (ex as ManagementException)?.ErrorCode.ToString()
        };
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
        lock (_lock)
        {
            _lastSetFanMode = -1;
            _lastSetCpuSpeed = -1;
            _lastSetGpuSpeed = -1;
        }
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
            if (force && !SetFanBehavior((byte)mode)) return InvalidateFailedFanTargets();
            if (mode == 2)
            {
                if ((force || cpuSpeed != _lastSetCpuSpeed) && !SetCpuFanSpeed(cpuSpeed)) return InvalidateFailedFanTargets();
                if ((force || gpuSpeed != _lastSetGpuSpeed) && !SetGpuFanSpeed(gpuSpeed)) return InvalidateFailedFanTargets();
            }
            _lastSetFanMode = mode;
            _lastSetCpuSpeed = cpuSpeed;
            _lastSetGpuSpeed = gpuSpeed;
            return true;
        }
    }

    private bool InvalidateFailedFanTargets()
    {
        InvalidateFanTargets();
        return false;
    }

    public FanReferenceIdentity GetSystemIdentity()
    {
        lock (_lock) return GetSystemIdentityLocked();
    }

    private FanReferenceIdentity GetSystemIdentityLocked()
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

        return _cachedSystemIdentity = new FanReferenceIdentity(model, bios, ec)
        {
            BoardProduct = MacanFanReference.IsModel(model) || DiscoveryFanReference.IsModel(model) ||
                ZpcFanReference.IsModel(model) || ZpdFanReference.IsModel(model) ||
                ClubmanFanReference.IsModel(model) || Phn1672FanReference.IsModel(model) ? AcerModel.BoardProduct : null
        };
    }

    public bool ProbeCoolBoostSupport()
    {
        lock (_lock) return ProbeCoolBoostSupportLocked();
    }

    private bool ProbeCoolBoostSupportLocked()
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
        lock (_lock) return ProbeNativeFanTableSupportLocked();
    }

    private bool ProbeNativeFanTableSupportLocked()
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
            @"(?<![A-Za-z0-9])(ANV16-[A-Za-z0-9]+|ANV16S-[A-Za-z0-9]+|ANV15-51|NL16-71G|PHN16-73|PHN16S-71|PT314-51s)(?![A-Za-z0-9])",
            RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
    }
}
