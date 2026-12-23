using System;
using System.Runtime.InteropServices;

namespace PreySense.Helpers
{
    public static partial class DisplayManager
    {
        [DllImport("user32.dll", CharSet = CharSet.Ansi)]
        private static extern bool EnumDisplaySettings(string? deviceName, int modeNum, ref DEVMODE devMode);

        [DllImport("user32.dll", CharSet = CharSet.Ansi)]
        private static extern int ChangeDisplaySettingsEx(string? lpszDeviceName, ref DEVMODE lpDevMode, IntPtr hwnd, int dwflags, IntPtr lParam);

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Ansi)]
        public struct DISPLAY_DEVICE
        {
            public int cb;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string DeviceName;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceString;
            public int StateFlags;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceID;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceKey;
        }

        [DllImport("user32.dll", CharSet = CharSet.Ansi)]
        private static extern bool EnumDisplayDevices(string? lpDevice, uint iDevNum, ref DISPLAY_DEVICE lpDisplayDevice, uint dwFlags);

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Ansi)]
        public struct DEVMODE
        {
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmDeviceName;
            public short dmSpecVersion, dmDriverVersion, dmSize, dmDriverExtra;
            public int dmFields, dmPositionX, dmPositionY, dmDisplayOrientation, dmDisplayFixedOutput;
            public short dmColor, dmDuplex, dmYResolution, dmTTOption, dmCollate;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmFormName;
            public short dmLogPixels;
            public int dmBitsPerPel, dmPelsWidth, dmPelsHeight, dmDisplayFlags, dmDisplayFrequency;
            public int dmICMMethod, dmICMIntent, dmMediaType, dmDitherType, dmReserved1, dmReserved2, dmPanningWidth, dmPanningHeight;
        }


        public static string? GetPrimaryDeviceName()
        {
            var dispDev = new DISPLAY_DEVICE();
            dispDev.cb = Marshal.SizeOf(typeof(DISPLAY_DEVICE));
            uint devIdx = 0;
            while (EnumDisplayDevices(null, devIdx, ref dispDev, 0))
            {
                if ((dispDev.StateFlags & 4) != 0) // DISPLAY_DEVICE_PRIMARY_DEVICE
                {
                    return dispDev.DeviceName;
                }
                devIdx++;
            }
            return null;
        }

        private static readonly object PrimaryGpuNameGate = new();
        private static string? _cachedPrimaryGpuName;
        private static bool _hasCachedPrimaryGpuName;

        /// <summary>Drops the cached primary adapter label after display/MUX/resume topology changes.</summary>
        public static void InvalidatePrimaryDisplayGpuNameCache()
        {
            lock (PrimaryGpuNameGate)
            {
                _cachedPrimaryGpuName = null;
                _hasCachedPrimaryGpuName = false;
                _cachedPanelGpuName = null;
                _hasCachedPanelGpuName = false;
                _displayTopologyRevision++;
            }
        }

        /// <summary>Windows' active primary-display adapter; this does not open a vendor GPU client.</summary>
        public static string? GetPrimaryDisplayGpuName()
        {
            int revision;
            lock (PrimaryGpuNameGate)
            {
                if (_hasCachedPrimaryGpuName)
                    return _cachedPrimaryGpuName;
                revision = _displayTopologyRevision;
            }

            string? name = QueryPrimaryDisplayGpuName();
            lock (PrimaryGpuNameGate)
            {
                if (revision != _displayTopologyRevision)
                    return name;
                _cachedPrimaryGpuName = name;
                _hasCachedPrimaryGpuName = true;
                return _cachedPrimaryGpuName;
            }
        }

        private static string? QueryPrimaryDisplayGpuName()
        {
            for (uint index = 0; ; index++)
            {
                var device = new DISPLAY_DEVICE { cb = Marshal.SizeOf<DISPLAY_DEVICE>() };
                if (!EnumDisplayDevices(null, index, ref device, 0)) return null;
                // DISPLAY_DEVICE_ATTACHED_TO_DESKTOP | DISPLAY_DEVICE_PRIMARY_DEVICE
                if ((device.StateFlags & 5) == 5)
                    return string.IsNullOrWhiteSpace(device.DeviceString) ? null : device.DeviceString.Trim();
            }
        }

        /// <summary>Checks current desktop adapters without opening a vendor driver client.</summary>
        public static bool CanDisableNvidiaDisplayAdapter()
        {
            bool primaryConfirmed = false;
            for (uint index = 0; ; index++)
            {
                var device = new DISPLAY_DEVICE { cb = Marshal.SizeOf<DISPLAY_DEVICE>() };
                if (!EnumDisplayDevices(null, index, ref device, 0)) return primaryConfirmed;
                if ((device.StateFlags & 1) == 0) continue;
                if (!device.DeviceID.StartsWith("PCI\\VEN_", StringComparison.OrdinalIgnoreCase) ||
                    device.DeviceID.StartsWith("PCI\\VEN_10DE", StringComparison.OrdinalIgnoreCase))
                    return false;
                primaryConfirmed |= (device.StateFlags & 4) != 0;
            }
        }

        public static System.Collections.Generic.List<int> GetSupportedRefreshRates()
        {
            string? device = GetBuiltInPanelDeviceName();
            return device is null ? [] : GetSupportedRefreshRatesForDevice(device);
        }

        public static int GetCurrentRefreshRate()
        {
            string? devName = GetBuiltInPanelDeviceName();
            if (devName is null) return 0;
            DEVMODE dm = new();
            dm.dmSize = (short)Marshal.SizeOf(typeof(DEVMODE));
            if (EnumDisplaySettings(devName, -1, ref dm))
            {
                return dm.dmDisplayFrequency;
            }
            return 0;
        }

        public static bool SetRefreshRate(int hz)
            => SetRefreshRateForSource(GetBuiltInPanelDeviceName(), hz, source =>
                string.Equals(source, GetBuiltInPanelDeviceName(), StringComparison.OrdinalIgnoreCase));

        private static bool SetRefreshRateForSource(string? devName, int hz, Func<string, bool> validateSource)
        {
            try
            {
                if (devName is null) return false;
                DEVMODE currentDm = new();
                currentDm.dmSize = (short)Marshal.SizeOf(typeof(DEVMODE));
                if (!EnumDisplaySettings(devName, -1, ref currentDm))
                {
                    AppLogger.Log($"DisplayManager: Failed to get current display settings for {devName ?? "primary"}");
                    return false;
                }

                if (currentDm.dmDisplayFrequency == hz)
                {
                    AppLogger.Log($"DisplayManager: {hz}Hz is already active on {devName ?? "primary"}.");
                    return true;
                }

                DEVMODE targetDm = new();
                targetDm.dmSize = (short)Marshal.SizeOf(typeof(DEVMODE));
                int modeNum = 0;
                bool found = false;
                while (EnumDisplaySettings(devName, modeNum++, ref targetDm))
                {
                    if (IsSameDisplayMode(currentDm, targetDm) && targetDm.dmDisplayFrequency == hz)
                    {
                        found = true;
                        break;
                    }
                }
                if (!found)
                    return false;

                if (!validateSource(devName))
                    return false;

                const int displayFrequencyField = 0x00400000;
                currentDm.dmFields = displayFrequencyField;
                currentDm.dmDisplayFrequency = hz;
                int result = ChangeDisplaySettingsEx(devName, ref currentDm, IntPtr.Zero, 0, IntPtr.Zero);

                AppLogger.Log($"DisplayManager: Set refresh rate on {devName} to {hz}Hz, result={result}");
                return result == 0;
            }
            catch (Exception ex)
            {
                AppLogger.Log($"DisplayManager: Failed to set refresh rate to {hz}Hz: {ex.Message}");
            }
            return false;
        }

        internal static (string? PanelId, int CurrentRate, System.Collections.Generic.IReadOnlyList<int> SupportedRates) ReadInternalPanel()
        {
            try
            {
                using var connections = new System.Management.ManagementObjectSearcher(@"root\WMI",
                    "SELECT InstanceName FROM WmiMonitorConnectionParams WHERE Active = TRUE " +
                    "AND (VideoOutputTechnology = 2147483648 OR VideoOutputTechnology = 6 OR VideoOutputTechnology = 11)");
                using var rows = connections.Get();
                foreach (System.Management.ManagementBaseObject row in rows)
                {
                    using (row)
                    {
                        if (row["InstanceName"] is not string instance)
                            continue;

                        string? panelId = ReadPanelId(instance);
                        string? device = FindPanelDevice(instance);
                        if (device is null)
                            return (panelId, 0, []);

                        DEVMODE dm = new() { dmSize = (short)Marshal.SizeOf<DEVMODE>() };
                        int current = EnumDisplaySettings(device, -1, ref dm) && dm.dmDisplayFrequency > 1
                            ? dm.dmDisplayFrequency : 0;
                        return (panelId, current, GetSupportedRefreshRatesForDevice(device));
                    }
                }
            }
            catch (System.Management.ManagementException)
            {
                // The WMI monitor provider can be unavailable in remote sessions.
            }

            return (null, 0, []);
        }

        private static string? ReadPanelId(string instance)
        {
            // WmiMonitorConnectionParams instance names include the EDID vendor/product ID.
            string[] parts = instance.Split('\\');
            return parts.Length == 3 && parts[0].Equals("DISPLAY", StringComparison.OrdinalIgnoreCase)
                ? parts[1] : null;
        }

        private static string? FindPanelDevice(string instance)
        {
            const int attachedToDesktop = 1;
            const uint getDeviceInterfaceName = 1;
            for (uint adapterIndex = 0; ; adapterIndex++)
            {
                var adapter = new DISPLAY_DEVICE { cb = Marshal.SizeOf<DISPLAY_DEVICE>() };
                if (!EnumDisplayDevices(null, adapterIndex, ref adapter, 0))
                    return null;
                if ((adapter.StateFlags & attachedToDesktop) == 0)
                    continue;

                for (uint monitorIndex = 0; ; monitorIndex++)
                {
                    var monitor = new DISPLAY_DEVICE { cb = Marshal.SizeOf<DISPLAY_DEVICE>() };
                    if (!EnumDisplayDevices(adapter.DeviceName, monitorIndex, ref monitor, getDeviceInterfaceName))
                        break;
                    if (IsSameMonitor(instance, monitor.DeviceID))
                        return adapter.DeviceName;
                }
            }
        }

        internal static bool IsSameMonitor(string instance, string interfaceName)
        {
            const string prefix = @"\\?\";
            if (string.IsNullOrEmpty(interfaceName) || !interfaceName.StartsWith(prefix, StringComparison.Ordinal))
                return false;

            int classSeparator = interfaceName.LastIndexOf("#{", StringComparison.Ordinal);
            int instanceSuffix = instance.LastIndexOf('_');
            if (classSeparator <= prefix.Length || instanceSuffix < 0)
                return false;

            string deviceInstance = interfaceName[prefix.Length..classSeparator].Replace('#', '\\');
            return instance.AsSpan(0, instanceSuffix).Equals(deviceInstance, StringComparison.OrdinalIgnoreCase);
        }

        internal static bool IsSameDisplayMode(DEVMODE current, DEVMODE candidate) =>
            candidate.dmPelsWidth == current.dmPelsWidth && candidate.dmPelsHeight == current.dmPelsHeight &&
            candidate.dmBitsPerPel == current.dmBitsPerPel &&
            candidate.dmDisplayOrientation == current.dmDisplayOrientation &&
            candidate.dmDisplayFixedOutput == current.dmDisplayFixedOutput &&
            candidate.dmDisplayFlags == current.dmDisplayFlags;

        private static System.Collections.Generic.List<int> GetSupportedRefreshRatesForDevice(string devName)
        {
            DEVMODE current = new() { dmSize = (short)Marshal.SizeOf(typeof(DEVMODE)) };
            return EnumDisplaySettings(devName, -1, ref current) ? GetSupportedRefreshRatesForDevice(devName, current) : [];
        }

        private static System.Collections.Generic.List<int> GetSupportedRefreshRatesForDevice(string devName, DEVMODE current)
        {
            var rates = new System.Collections.Generic.List<int>();
            DEVMODE dm = new() { dmSize = (short)Marshal.SizeOf(typeof(DEVMODE)) };
            if (current.dmDisplayFrequency > 1)
                rates.Add(current.dmDisplayFrequency);
            int modeNum = 0;
            while (EnumDisplaySettings(devName, modeNum, ref dm))
            {
                if (IsSameDisplayMode(current, dm) && dm.dmDisplayFrequency > 1 && !rates.Contains(dm.dmDisplayFrequency))
                    rates.Add(dm.dmDisplayFrequency);
                modeNum++;
            }
            rates.Sort();
            return rates;
        }

    }
}
