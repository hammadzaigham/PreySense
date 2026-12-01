using System;
using System.Runtime.InteropServices;

namespace PreySense.Helpers
{
    public static class DisplayManager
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

        private const int DM_DISPLAYFREQUENCY = 0x400000;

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

        /// <summary>Windows' active primary-display adapter; this does not open a vendor GPU client.</summary>
        public static string? GetPrimaryDisplayGpuName()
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

        public static System.Collections.Generic.List<int> GetSupportedRefreshRates()
        {
            var rates = new System.Collections.Generic.List<int>();
            string? devName = GetPrimaryDeviceName();
            if (devName is null) return rates;
            DEVMODE dm = new();
            dm.dmSize = (short)Marshal.SizeOf(typeof(DEVMODE));
            int modeNum = 0;
            while (EnumDisplaySettings(devName, modeNum, ref dm))
            {
                if (dm.dmDisplayFrequency > 0 && !rates.Contains(dm.dmDisplayFrequency))
                {
                    rates.Add(dm.dmDisplayFrequency);
                }
                modeNum++;
            }
            rates.Sort();
            return rates;
        }

        public static int GetCurrentRefreshRate()
        {
            string? devName = GetPrimaryDeviceName();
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
        {
            try
            {
                string? devName = GetPrimaryDeviceName();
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
                DEVMODE fallbackDm = new();
                bool foundExact = false;
                bool foundFallback = false;
                int modeNum = 0;
                while (EnumDisplaySettings(devName, modeNum, ref targetDm))
                {
                    if (targetDm.dmPelsWidth == currentDm.dmPelsWidth &&
                        targetDm.dmPelsHeight == currentDm.dmPelsHeight &&
                        targetDm.dmDisplayFrequency == hz)
                    {
                        if (!foundFallback)
                        {
                            fallbackDm = targetDm;
                            foundFallback = true;
                        }
                        if (targetDm.dmBitsPerPel == currentDm.dmBitsPerPel &&
                            targetDm.dmDisplayOrientation == currentDm.dmDisplayOrientation &&
                            targetDm.dmDisplayFixedOutput == currentDm.dmDisplayFixedOutput)
                        {
                            foundExact = true;
                            break;
                        }
                    }
                    modeNum++;
                }

                if (!foundExact)
                {
                    if (foundFallback)
                    {
                        targetDm = fallbackDm;
                    }
                    else
                    {
                        targetDm = currentDm;
                        targetDm.dmDisplayFrequency = hz;
                        targetDm.dmFields = DM_DISPLAYFREQUENCY | 0x80000 | 0x100000;
                    }
                }

                int result = ChangeDisplaySettingsEx(devName, ref targetDm, IntPtr.Zero, 0, IntPtr.Zero);

                AppLogger.Log($"DisplayManager: Set refresh rate on {devName} to {hz}Hz, result={result}");
                return result == 0;
            }
            catch (Exception ex)
            {
                AppLogger.Log($"DisplayManager: Failed to set refresh rate to {hz}Hz: {ex.Message}");
            }
            return false;
        }

        public static string? GetInternalDisplayEdidSummary()
        {
            try
            {
                using var searcher = new System.Management.ManagementObjectSearcher(@"root\WMI",
                    "SELECT InstanceName, ManufacturerName, UserFriendlyName, ProductCodeID FROM WmiMonitorID");
                string? fallback = null;
                foreach (System.Management.ManagementBaseObject item in searcher.Get())
                {
                    using (item)
                    {
                        string instance = item["InstanceName"]?.ToString() ?? string.Empty;
                        string mfg = DecodeUInt16String(item["ManufacturerName"] as ushort[]);
                        string name = DecodeUInt16String(item["UserFriendlyName"] as ushort[]);
                        string prod = DecodeUInt16String(item["ProductCodeID"] as ushort[]);
                        string summary = !string.IsNullOrWhiteSpace(name)
                            ? $"{mfg} {name} ({prod})".Trim()
                            : $"{mfg} {prod}".Trim();
                        if (string.IsNullOrWhiteSpace(summary)) continue;
                        fallback ??= summary;
                        if (IsInternalMonitorInstance(instance))
                            return summary;
                    }
                }
                return fallback;
            }
            catch
            {
                return null;
            }
        }

        public static (System.Collections.Generic.List<int> InternalRates, System.Collections.Generic.List<int> ExternalRates) GetInternalAndExternalRefreshRates()
        {
            var internalRates = new System.Collections.Generic.List<int>();
            var externalRates = new System.Collections.Generic.List<int>();
            try
            {
                var attachedDevices = new System.Collections.Generic.List<(string DeviceName, bool IsPrimary)>();
                for (uint i = 0; ; i++)
                {
                    var dd = new DISPLAY_DEVICE { cb = Marshal.SizeOf<DISPLAY_DEVICE>() };
                    if (!EnumDisplayDevices(null, i, ref dd, 0)) break;
                    if ((dd.StateFlags & 1) != 0) // DISPLAY_DEVICE_ATTACHED_TO_DESKTOP
                        attachedDevices.Add((dd.DeviceName, (dd.StateFlags & 4) != 0));
                }

                if (attachedDevices.Count == 1)
                {
                    internalRates.AddRange(GetSupportedRefreshRatesForDevice(attachedDevices[0].DeviceName));
                    return (internalRates, externalRates);
                }

                foreach (var (devName, isPrimary) in attachedDevices)
                {
                    var rates = GetSupportedRefreshRatesForDevice(devName);
                    if (isPrimary && internalRates.Count == 0)
                        internalRates.AddRange(rates);
                    else
                        foreach (int r in rates)
                            if (!externalRates.Contains(r)) externalRates.Add(r);
                }
                internalRates.Sort();
                externalRates.Sort();
            }
            catch { }
            return (internalRates, externalRates);
        }

        private static System.Collections.Generic.List<int> GetSupportedRefreshRatesForDevice(string devName)
        {
            var rates = new System.Collections.Generic.List<int>();
            DEVMODE dm = new() { dmSize = (short)Marshal.SizeOf(typeof(DEVMODE)) };
            int modeNum = 0;
            while (EnumDisplaySettings(devName, modeNum, ref dm))
            {
                if (dm.dmDisplayFrequency > 1 && !rates.Contains(dm.dmDisplayFrequency))
                    rates.Add(dm.dmDisplayFrequency);
                modeNum++;
            }
            rates.Sort();
            return rates;
        }

        private static bool IsInternalMonitorInstance(string instanceName)
        {
            if (string.IsNullOrWhiteSpace(instanceName)) return false;
            try
            {
                using var searcher = new System.Management.ManagementObjectSearcher(@"root\WMI",
                    "SELECT InstanceName, VideoOutputTechnology FROM WmiMonitorConnectionParams");
                foreach (System.Management.ManagementBaseObject item in searcher.Get())
                {
                    using (item)
                    {
                        if (string.Equals(item["InstanceName"]?.ToString(), instanceName, StringComparison.OrdinalIgnoreCase)
                            && item["VideoOutputTechnology"] is uint tech)
                        {
                            // D3DKMDT_VOT_INTERNAL = 0x80000000, LVDS = 6, DISPLAYPORT_EMBEDDED = 11
                            return tech is 0x80000000u or 6u or 11u;
                        }
                    }
                }
            }
            catch { }
            return false;
        }

        private static string DecodeUInt16String(ushort[]? values)
        {
            if (values is null || values.Length == 0) return string.Empty;
            var chars = new char[values.Length];
            int count = 0;
            foreach (ushort v in values)
            {
                if (v == 0) break;
                chars[count++] = (char)v;
            }
            return new string(chars, 0, count).Trim();
        }
    }
}
