using System;
using System.Collections.Generic;
using System.Globalization;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace PreySense.Battery;

public enum BatteryPowerState
{
    Unavailable = 0,
    Charging,
    Discharging,
    DischargingOnAc,
    Idle
}

public readonly record struct BatteryPowerReading(
    double? PowerWatts,
    int? RateMilliwatts,
    bool IsAcConnected,
    float? BatteryPercent,
    BatteryPowerState State,
    bool IsRelativeUnits = false,
    bool IsUnsupported = false,
    bool HasBattery = false,
    uint? RemainingMwh = null,
    uint? VoltageMv = null,
    int? RuntimeSeconds = null)
{
    public static readonly BatteryPowerReading Unavailable = new(
        PowerWatts: null,
        RateMilliwatts: null,
        IsAcConnected: false,
        BatteryPercent: null,
        State: BatteryPowerState.Unavailable,
        IsRelativeUnits: false,
        IsUnsupported: false,
        HasBattery: false);

    public string FormattedWatts => BatteryPowerInterpreter.FormatSignedWatts(PowerWatts);
}

public readonly record struct BatteryDeviceStatus(
    uint Capabilities,
    uint PowerState,
    int RateMilliwatts,
    bool IsSystemBattery = true,
    uint? RemainingMwh = null,
    uint? VoltageMv = null);

public readonly record struct SystemPowerInfo(
    bool IsValid,
    bool IsAcConnected,
    float? BatteryPercent,
    int? RuntimeSeconds = null);

public static class BatteryPowerInterpreter
{
    public const int BatteryUnknownRate = unchecked((int)0x80000000);
    public const uint BatteryCapacityRelative = 0x40000000u;
    public const uint BatterySystemBattery = 0x80000000u;
    public const uint BatteryPowerOnLine = 0x00000001u;

    public static string FormatSignedWatts(double? powerWatts)
    {
        if (powerWatts is not double watts || double.IsNaN(watts) || double.IsInfinity(watts))
            return "—";

        // Treat tiny rounding noise around zero as exact 0.0 W, without masking real non-zero rates.
        if (Math.Abs(watts) < 0.05)
            return "0.0 W";

        string magnitude = Math.Abs(watts).ToString("0.0", CultureInfo.InvariantCulture);
        return watts > 0
            ? $"+{magnitude} W"
            : $"−{magnitude} W";
    }

    public static BatteryPowerReading InterpretRate(
        int rawRateMw,
        uint capabilities,
        bool isAcConnected,
        float? batteryPercent = null,
        bool hasBattery = true)
    {
        if (!hasBattery)
        {
            return new BatteryPowerReading(
                PowerWatts: null,
                RateMilliwatts: null,
                IsAcConnected: isAcConnected,
                BatteryPercent: batteryPercent,
                State: BatteryPowerState.Unavailable,
                IsRelativeUnits: false,
                IsUnsupported: true,
                HasBattery: false);
        }

        if ((capabilities & BatteryCapacityRelative) != 0)
        {
            return new BatteryPowerReading(
                PowerWatts: null,
                RateMilliwatts: null,
                IsAcConnected: isAcConnected,
                BatteryPercent: batteryPercent,
                State: BatteryPowerState.Unavailable,
                IsRelativeUnits: true,
                IsUnsupported: true,
                HasBattery: true);
        }

        if (rawRateMw == BatteryUnknownRate)
        {
            return new BatteryPowerReading(
                PowerWatts: null,
                RateMilliwatts: null,
                IsAcConnected: isAcConnected,
                BatteryPercent: batteryPercent,
                State: BatteryPowerState.Unavailable,
                IsRelativeUnits: false,
                IsUnsupported: false,
                HasBattery: true);
        }

        double watts = rawRateMw / 1000.0;
        BatteryPowerState state = rawRateMw switch
        {
            > 0 => BatteryPowerState.Charging,
            < 0 => isAcConnected ? BatteryPowerState.DischargingOnAc : BatteryPowerState.Discharging,
            0 => BatteryPowerState.Idle
        };

        return new BatteryPowerReading(
            PowerWatts: watts,
            RateMilliwatts: rawRateMw,
            IsAcConnected: isAcConnected,
            BatteryPercent: batteryPercent,
            State: state,
            IsRelativeUnits: false,
            IsUnsupported: false,
            HasBattery: true);
    }

    public static BatteryPowerReading Aggregate(
        IReadOnlyList<BatteryDeviceStatus> devices,
        SystemPowerInfo systemPower)
    {
        bool acConnected = systemPower.IsValid && systemPower.IsAcConnected;
        float? percent = systemPower.IsValid ? systemPower.BatteryPercent : null;

        if (devices.Count == 0)
            return InterpretRate(BatteryUnknownRate, 0, acConnected, percent, hasBattery: false);

        bool anyBattery = false;
        bool anyRelative = false;
        bool anyValidRate = false;
        long totalRateMw = 0;

        for (int i = 0; i < devices.Count; i++)
        {
            var dev = devices[i];
            if (!dev.IsSystemBattery)
                continue;

            anyBattery = true;
            if (!systemPower.IsValid && (dev.PowerState & BatteryPowerOnLine) != 0)
                acConnected = true;

            if ((dev.Capabilities & BatteryCapacityRelative) != 0)
            {
                anyRelative = true;
                continue;
            }

            if (dev.RateMilliwatts == BatteryUnknownRate)
                continue;

            anyValidRate = true;
            totalRateMw += dev.RateMilliwatts;
        }

        if (!anyBattery)
            return InterpretRate(BatteryUnknownRate, 0, acConnected, percent, hasBattery: false);

        if (!anyValidRate)
        {
            return new BatteryPowerReading(
                PowerWatts: null,
                RateMilliwatts: null,
                IsAcConnected: acConnected,
                BatteryPercent: percent,
                State: BatteryPowerState.Unavailable,
                IsRelativeUnits: anyRelative,
                IsUnsupported: anyRelative,
                HasBattery: true,
                RemainingMwh: devices.Count == 1 ? devices[0].RemainingMwh : null,
                VoltageMv: devices.Count == 1 ? devices[0].VoltageMv : null,
                RuntimeSeconds: systemPower.RuntimeSeconds);
        }

        int clampedRate = (int)Math.Clamp(totalRateMw, int.MinValue + 1L, int.MaxValue);
        var reading = InterpretRate(clampedRate, 0, acConnected, percent, hasBattery: true);
        if (devices.Count == 1 && devices[0].IsSystemBattery)
            reading = reading with { RemainingMwh = devices[0].RemainingMwh, VoltageMv = devices[0].VoltageMv };
        return reading with { RuntimeSeconds = systemPower.RuntimeSeconds };
    }
}

internal interface IBatteryDeviceTransport : IDisposable
{
    SystemPowerInfo GetSystemPowerInfo();
    IReadOnlyList<string> EnumerateBatteryDevicePaths();
    IBatteryDeviceHandle? OpenDevice(string devicePath);
}

internal interface IBatteryDeviceHandle : IDisposable
{
    bool TryQueryTag(out uint tag);
    bool TryQueryInformation(uint tag, out uint capabilities);
    bool TryQueryStatus(uint tag, out uint powerState, out int rateMilliwatts);
    bool TryQueryStatus(uint tag, out uint powerState, out int rateMilliwatts, out uint? capacity, out uint? voltage)
    {
        capacity = voltage = null;
        return TryQueryStatus(tag, out powerState, out rateMilliwatts);
    }
}

public sealed class BatteryPowerReader : IDisposable
{
    private sealed class CachedBatteryDevice : IDisposable
    {
        public string Path { get; }
        public IBatteryDeviceHandle Handle { get; }
        public uint Tag { get; set; }
        public uint Capabilities { get; set; }
        public bool HasInfo { get; set; }

        public CachedBatteryDevice(string path, IBatteryDeviceHandle handle)
        {
            Path = path;
            Handle = handle;
        }

        public void Dispose() => Handle.Dispose();
    }

    private readonly IBatteryDeviceTransport _transport;
    private readonly bool _ownsTransport;
    private readonly object _lock = new();
    private readonly List<CachedBatteryDevice> _cachedDevices = new();
    private bool _enumerated;
    private bool _disposed;

    public BatteryPowerReader()
        : this(new Win32BatteryDeviceTransport(), ownsTransport: true)
    {
    }

    internal BatteryPowerReader(IBatteryDeviceTransport transport, bool ownsTransport = false)
    {
        _transport = transport ?? throw new ArgumentNullException(nameof(transport));
        _ownsTransport = ownsTransport;
    }

    public BatteryPowerReading Read()
    {
        lock (_lock)
        {
            if (_disposed)
                return BatteryPowerReading.Unavailable;

            var systemPower = _transport.GetSystemPowerInfo();
            if (!TryReadCached(out var statuses))
            {
                ClearCacheLocked();
                TryReadCached(out statuses);
            }

            return BatteryPowerInterpreter.Aggregate(statuses, systemPower);
        }
    }

    public void InvalidateCache()
    {
        lock (_lock)
        {
            ClearCacheLocked();
        }
    }

    private bool TryReadCached(out List<BatteryDeviceStatus> statuses)
    {
        statuses = new List<BatteryDeviceStatus>();

        if (!_enumerated)
        {
            _enumerated = true;
            var paths = _transport.EnumerateBatteryDevicePaths();
            for (int i = 0; i < paths.Count; i++)
            {
                var handle = _transport.OpenDevice(paths[i]);
                if (handle != null)
                    _cachedDevices.Add(new CachedBatteryDevice(paths[i], handle));
            }
        }

        if (_cachedDevices.Count == 0)
            return true;

        for (int i = 0; i < _cachedDevices.Count; i++)
        {
            var dev = _cachedDevices[i];
            if (dev.Tag == 0)
            {
                if (!dev.Handle.TryQueryTag(out uint tag) || tag == 0)
                    return false;
                dev.Tag = tag;
                dev.HasInfo = false;
            }

            if (!dev.HasInfo)
            {
                if (!dev.Handle.TryQueryInformation(dev.Tag, out uint capabilities))
                    return false;
                dev.Capabilities = capabilities;
                dev.HasInfo = true;
            }

            if (!dev.Handle.TryQueryStatus(dev.Tag, out uint powerState, out int rateMw, out uint? capacity, out uint? voltage))
            {
                // Tag may have changed (battery swap or sleep/resume). Re-query tag once before full re-enum.
                dev.Tag = 0;
                dev.HasInfo = false;
                if (!dev.Handle.TryQueryTag(out uint newTag) || newTag == 0)
                    return false;
                dev.Tag = newTag;
                if (!dev.Handle.TryQueryInformation(dev.Tag, out uint newCaps))
                    return false;
                dev.Capabilities = newCaps;
                dev.HasInfo = true;
                if (!dev.Handle.TryQueryStatus(dev.Tag, out powerState, out rateMw, out capacity, out voltage))
                    return false;
            }

            bool isSystemBattery = (dev.Capabilities & BatteryPowerInterpreter.BatterySystemBattery) != 0;
            statuses.Add(new BatteryDeviceStatus(dev.Capabilities, powerState, rateMw, isSystemBattery,
                (dev.Capabilities & BatteryPowerInterpreter.BatteryCapacityRelative) == 0 ? capacity : null, voltage));
        }

        return true;
    }

    private void ClearCacheLocked()
    {
        for (int i = 0; i < _cachedDevices.Count; i++)
            _cachedDevices[i].Dispose();
        _cachedDevices.Clear();
        _enumerated = false;
    }

    public void Dispose()
    {
        lock (_lock)
        {
            if (_disposed) return;
            _disposed = true;
            ClearCacheLocked();
            if (_ownsTransport)
                _transport.Dispose();
        }
    }
}

internal sealed unsafe class Win32BatteryDeviceTransport : IBatteryDeviceTransport
{
    private static readonly Guid GuidDevinterfaceBattery = new(0x72631e54, 0x78a4, 0x11d0, 0xbc, 0xf7, 0x00, 0xaa, 0x00, 0xb7, 0xb3, 0x2a);

    private const uint DigcfPresent = 0x00000002;
    private const uint DigcfDeviceInterface = 0x00000010;
    private const uint GenericRead = 0x80000000;
    private const uint FileShareRead = 0x00000001;
    private const uint FileShareWrite = 0x00000002;
    private const uint OpenExisting = 3;
    private const uint FileAttributeNormal = 0x00000080;

    private const uint IoctlBatteryQueryTag = 0x00294040;
    private const uint IoctlBatteryQueryInformation = 0x00294044;
    private const uint IoctlBatteryQueryStatus = 0x0029404C;

    [StructLayout(LayoutKind.Sequential)]
    private struct SYSTEM_POWER_STATUS
    {
        public byte ACLineStatus;
        public byte BatteryFlag;
        public byte BatteryLifePercent;
        public byte SystemStatusFlag;
        public int BatteryLifeTime;
        public int BatteryFullLifeTime;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct SP_DEVICE_INTERFACE_DATA
    {
        public uint cbSize;
        public Guid InterfaceClassGuid;
        public uint Flags;
        public IntPtr Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BATTERY_QUERY_INFORMATION
    {
        public uint BatteryTag;
        public int InformationLevel;
        public uint AtRate;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BATTERY_INFORMATION
    {
        public uint Capabilities;
        public byte Technology;
        public byte Reserved0;
        public byte Reserved1;
        public byte Reserved2;
        public uint Chemistry;
        public uint DesignedCapacity;
        public uint FullChargedCapacity;
        public uint DefaultAlert1;
        public uint DefaultAlert2;
        public uint CriticalBias;
        public uint CycleCount;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BATTERY_WAIT_STATUS
    {
        public uint BatteryTag;
        public uint Timeout;
        public uint PowerState;
        public uint LowCapacity;
        public uint HighCapacity;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BATTERY_STATUS
    {
        public uint PowerState;
        public uint Capacity;
        public uint Voltage;
        public int Rate;
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetSystemPowerStatus(out SYSTEM_POWER_STATUS lpSystemPowerStatus);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr SetupDiGetClassDevs(ref Guid ClassGuid, IntPtr Enumerator, IntPtr hwndParent, uint Flags);

    [DllImport("setupapi.dll", SetLastError = true)]
    private static extern bool SetupDiEnumDeviceInterfaces(
        IntPtr DeviceInfoSet,
        IntPtr DeviceInfoData,
        ref Guid InterfaceClassGuid,
        uint MemberIndex,
        ref SP_DEVICE_INTERFACE_DATA DeviceInterfaceData);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool SetupDiGetDeviceInterfaceDetail(
        IntPtr DeviceInfoSet,
        ref SP_DEVICE_INTERFACE_DATA DeviceInterfaceData,
        IntPtr DeviceInterfaceDetailData,
        uint DeviceInterfaceDetailDataSize,
        out uint RequiredSize,
        IntPtr DeviceInfoData);

    [DllImport("setupapi.dll", SetLastError = true)]
    private static extern bool SetupDiDestroyDeviceInfoList(IntPtr DeviceInfoSet);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern SafeFileHandle CreateFile(
        string lpFileName,
        uint dwDesiredAccess,
        uint dwShareMode,
        IntPtr lpSecurityAttributes,
        uint dwCreationDisposition,
        uint dwFlagsAndAttributes,
        IntPtr hTemplateFile);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool DeviceIoControl(
        SafeFileHandle hDevice,
        uint dwIoControlCode,
        void* lpInBuffer,
        uint nInBufferSize,
        void* lpOutBuffer,
        uint nOutBufferSize,
        out uint lpBytesReturned,
        IntPtr lpOverlapped);

    public SystemPowerInfo GetSystemPowerInfo()
    {
        if (!GetSystemPowerStatus(out var status) || status.ACLineStatus is not (0 or 1))
            return new SystemPowerInfo(false, false, null);

        bool onAc = status.ACLineStatus == 1;
        float? percent = status.BatteryLifePercent <= 100 ? status.BatteryLifePercent : null;
        return new SystemPowerInfo(true, onAc, percent, status.BatteryLifeTime >= 0 ? status.BatteryLifeTime : null);
    }

    public IReadOnlyList<string> EnumerateBatteryDevicePaths()
    {
        var paths = new List<string>();
        Guid batteryGuid = GuidDevinterfaceBattery;
        IntPtr hDevInfo = SetupDiGetClassDevs(ref batteryGuid, IntPtr.Zero, IntPtr.Zero, DigcfPresent | DigcfDeviceInterface);
        if (hDevInfo == IntPtr.Zero || hDevInfo == new IntPtr(-1))
            return paths;

        try
        {
            var did = new SP_DEVICE_INTERFACE_DATA { cbSize = (uint)Marshal.SizeOf<SP_DEVICE_INTERFACE_DATA>() };
            uint index = 0;
            while (SetupDiEnumDeviceInterfaces(hDevInfo, IntPtr.Zero, ref batteryGuid, index++, ref did))
            {
                SetupDiGetDeviceInterfaceDetail(hDevInfo, ref did, IntPtr.Zero, 0, out uint reqSize, IntPtr.Zero);
                if (reqSize <= 4)
                    continue;

                IntPtr pDetail = Marshal.AllocHGlobal((int)reqSize);
                try
                {
                    Marshal.WriteInt32(pDetail, IntPtr.Size == 8 ? 8 : 6);
                    if (SetupDiGetDeviceInterfaceDetail(hDevInfo, ref did, pDetail, reqSize, out _, IntPtr.Zero))
                    {
                        string? path = Marshal.PtrToStringUni(IntPtr.Add(pDetail, 4));
                        if (!string.IsNullOrWhiteSpace(path))
                            paths.Add(path);
                    }
                }
                finally
                {
                    Marshal.FreeHGlobal(pDetail);
                }
            }
        }
        finally
        {
            SetupDiDestroyDeviceInfoList(hDevInfo);
        }

        return paths;
    }

    public IBatteryDeviceHandle? OpenDevice(string devicePath)
    {
        var handle = CreateFile(
            devicePath,
            GenericRead,
            FileShareRead | FileShareWrite,
            IntPtr.Zero,
            OpenExisting,
            FileAttributeNormal,
            IntPtr.Zero);

        if (handle.IsInvalid)
        {
            handle.Dispose();
            return null;
        }

        return new Win32BatteryDeviceHandle(handle);
    }

    public void Dispose() { }

    private sealed class Win32BatteryDeviceHandle : IBatteryDeviceHandle
    {
        private readonly SafeFileHandle _handle;

        public Win32BatteryDeviceHandle(SafeFileHandle handle)
        {
            _handle = handle;
        }

        public bool TryQueryTag(out uint tag)
        {
            uint waitMs = 0;
            uint localTag = 0;
            bool ok = DeviceIoControl(
                _handle,
                IoctlBatteryQueryTag,
                &waitMs,
                sizeof(uint),
                &localTag,
                sizeof(uint),
                out uint bytesReturned,
                IntPtr.Zero);
            tag = ok && bytesReturned >= sizeof(uint) ? localTag : 0;
            return ok && tag != 0;
        }

        public bool TryQueryInformation(uint tag, out uint capabilities)
        {
            var query = new BATTERY_QUERY_INFORMATION
            {
                BatteryTag = tag,
                InformationLevel = 0, // BatteryInformation
                AtRate = 0
            };
            BATTERY_INFORMATION info = default;
            bool ok = DeviceIoControl(
                _handle,
                IoctlBatteryQueryInformation,
                &query,
                (uint)sizeof(BATTERY_QUERY_INFORMATION),
                &info,
                (uint)sizeof(BATTERY_INFORMATION),
                out uint bytesReturned,
                IntPtr.Zero);
            capabilities = ok && bytesReturned >= sizeof(uint) ? info.Capabilities : 0;
            return ok && bytesReturned >= sizeof(uint);
        }

        public bool TryQueryStatus(uint tag, out uint powerState, out int rateMilliwatts)
            => TryQueryStatus(tag, out powerState, out rateMilliwatts, out _, out _);

        public bool TryQueryStatus(uint tag, out uint powerState, out int rateMilliwatts,
            out uint? capacity, out uint? voltage)
        {
            var wait = new BATTERY_WAIT_STATUS
            {
                BatteryTag = tag,
                Timeout = 0,
                PowerState = 0,
                LowCapacity = 0,
                HighCapacity = 0
            };
            BATTERY_STATUS status = default;
            bool ok = DeviceIoControl(
                _handle,
                IoctlBatteryQueryStatus,
                &wait,
                (uint)sizeof(BATTERY_WAIT_STATUS),
                &status,
                (uint)sizeof(BATTERY_STATUS),
                out uint bytesReturned,
                IntPtr.Zero);
            powerState = status.PowerState;
            rateMilliwatts = status.Rate;
            capacity = status.Capacity != uint.MaxValue ? status.Capacity : null;
            voltage = status.Voltage is > 0 and < uint.MaxValue ? status.Voltage : null;
            return ok && bytesReturned >= (uint)sizeof(BATTERY_STATUS);
        }

        public void Dispose() => _handle.Dispose();
    }
}
