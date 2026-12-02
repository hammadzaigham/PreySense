using System;
using System.Buffers;
using System.Diagnostics;
using System.Management;
using System.Runtime.InteropServices;
using System.Text;
using PreySense;

namespace PreySense.Helpers
{
    public static class DeviceHelper
    {
        private static readonly object PowerStateCacheGate = new();
        private static string? _cachedPowerStateHwId;
        private static int? _cachedPowerState;
        private static long _cachedPowerStateTicks;
        private static readonly long PowerStateCacheTicks = Stopwatch.Frequency; // ~1s

        private const uint DIGCF_PRESENT = 0x00000002;

        private static readonly Guid DisplayClassGuid = new Guid("4d36e968-e325-11ce-bfc1-08002be10318");

        [StructLayout(LayoutKind.Sequential)]
        private struct SP_DEVINFO_DATA
        {
            public int cbSize;
            public Guid classGuid;
            public int devInst;
            public IntPtr reserved;
        }

        [DllImport("setupapi.dll", SetLastError = true)]
        private static extern IntPtr SetupDiGetClassDevs(ref Guid classGuid, string? enumerator, IntPtr hwndParent, uint flags);

        [DllImport("setupapi.dll", SetLastError = true)]
        private static extern bool SetupDiEnumDeviceInfo(IntPtr deviceInfoSet, int memberIndex, ref SP_DEVINFO_DATA deviceInfoData);

        [DllImport("setupapi.dll", SetLastError = true)]
        private static extern bool SetupDiDestroyDeviceInfoList(IntPtr deviceInfoSet);

        [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Auto)]
        private static extern bool SetupDiGetDeviceRegistryProperty(IntPtr deviceInfoSet, ref SP_DEVINFO_DATA deviceInfoData, int property, out int propertyRegDataType, StringBuilder propertyBuffer, int propertyBufferSize, out int requiredSize);

        [DllImport("setupapi.dll", EntryPoint = "SetupDiGetDeviceRegistryPropertyW", SetLastError = true)]
        private static extern bool ReadDeviceProperty(IntPtr deviceInfoSet, ref SP_DEVINFO_DATA deviceInfoData,
            int property, out int dataType, byte[] buffer, int bufferSize, out int requiredSize);

        [DllImport("setupapi.dll", EntryPoint = "SetupDiGetDeviceRegistryPropertyW", SetLastError = true)]
        private static extern bool ReadDevicePropertyRef(IntPtr deviceInfoSet, ref SP_DEVINFO_DATA deviceInfoData,
            int property, out int dataType, ref byte buffer, int bufferSize, out int requiredSize);

        [DllImport("cfgmgr32.dll")]
        private static extern int CM_Get_DevNode_Status(out uint status, out uint problem, int device, uint flags);

        [DllImport("cfgmgr32.dll")]
        private static extern int CM_Disable_DevNode(int device, uint flags);

        [DllImport("cfgmgr32.dll")]
        private static extern int CM_Enable_DevNode(int device, uint flags);

        public static bool? ReadNvidiaDisplayDisabled() =>
            WithSingleNvidiaDisplay<bool>(device => CM_Get_DevNode_Status(out _, out uint problem, device, 0) == 0
                ? problem switch { 0 => false, 22 => true, _ => null }
                : null);

        public static void InvalidateDisplayDevicePowerStateCache()
        {
            lock (PowerStateCacheGate) _cachedPowerStateHwId = null;
        }

        public static bool SetNvidiaDisplayEnabled(bool enabled)
        {
            int? result = WithSingleNvidiaDisplay<int>(device =>
                enabled ? CM_Enable_DevNode(device, 0) : CM_Disable_DevNode(device, 0));
            if (result != 0)
                throw new InvalidOperationException(result.HasValue
                    ? $"Windows Configuration Manager returned 0x{result:X}."
                    : "Windows did not report exactly one NVIDIA display adapter.");
            InvalidateDisplayDevicePowerStateCache();
            return true;
        }

        private static T? WithSingleNvidiaDisplay<T>(Func<int, T?> operation) where T : struct
        {
            Guid displayGuid = DisplayClassGuid;
            IntPtr devices = SetupDiGetClassDevs(ref displayGuid, null, IntPtr.Zero, DIGCF_PRESENT);
            if (devices == IntPtr.Zero || devices == new IntPtr(-1)) return null;
            try
            {
                var info = new SP_DEVINFO_DATA { cbSize = Marshal.SizeOf<SP_DEVINFO_DATA>() };
                var ids = new byte[4096];
                int? device = null;
                for (int index = 0; SetupDiEnumDeviceInfo(devices, index, ref info); index++)
                {
                    if (!ReadDeviceProperty(devices, ref info, 1, out _, ids, ids.Length, out int size) ||
                        !Encoding.Unicode.GetString(ids, 0, size).Contains("VEN_10DE", StringComparison.OrdinalIgnoreCase))
                        continue;
                    if (device.HasValue) return null;
                    device = info.devInst;
                }
                return device.HasValue ? operation(device.Value) : null;
            }
            finally { SetupDiDestroyDeviceInfoList(devices); }
        }

        /// <summary>Reads Windows-maintained CM_POWER_DATA; does not query the GPU driver.</summary>
        public static int? GetDisplayDevicePowerState(string hardwareIdSubstring)
        {
            lock (PowerStateCacheGate)
            {
                long now = Stopwatch.GetTimestamp();
                if (string.Equals(_cachedPowerStateHwId, hardwareIdSubstring, StringComparison.OrdinalIgnoreCase)
                    && now - _cachedPowerStateTicks < PowerStateCacheTicks)
                    return _cachedPowerState;

                // Serialize cache misses with invalidation so a pre-refresh result
                // cannot be published after an adapter refresh invalidates it.
                int? state = QueryDisplayDevicePowerState(hardwareIdSubstring);
                _cachedPowerStateHwId = hardwareIdSubstring;
                _cachedPowerState = state;
                _cachedPowerStateTicks = now;
                return state;
            }
        }

        private static bool ContainsHardwareId(IntPtr devices, ref SP_DEVINFO_DATA info, string hardwareIdSubstring)
        {
            Span<byte> stackBuffer = stackalloc byte[1024];
            if (ReadDevicePropertyRef(devices, ref info, 1, out _, ref MemoryMarshal.GetReference(stackBuffer), stackBuffer.Length, out int size))
                return MemoryMarshal.Cast<byte, char>(stackBuffer.Slice(0, size & ~1)).Contains(hardwareIdSubstring.AsSpan(), StringComparison.OrdinalIgnoreCase);

            if (Marshal.GetLastWin32Error() != 122 || size is <= 1024 or > 16384)
                return false;

            byte[] rented = ArrayPool<byte>.Shared.Rent(size);
            try
            {
                return ReadDevicePropertyRef(devices, ref info, 1, out _, ref MemoryMarshal.GetReference(rented.AsSpan()), rented.Length, out size)
                    && MemoryMarshal.Cast<byte, char>(rented.AsSpan(0, size & ~1)).Contains(hardwareIdSubstring.AsSpan(), StringComparison.OrdinalIgnoreCase);
            }
            finally { ArrayPool<byte>.Shared.Return(rented); }
        }

        private static int? QueryDisplayDevicePowerState(string hardwareIdSubstring)
        {
            Guid displayGuid = DisplayClassGuid;
            IntPtr devices = SetupDiGetClassDevs(ref displayGuid, null, IntPtr.Zero, DIGCF_PRESENT);
            if (devices == IntPtr.Zero || devices == new IntPtr(-1)) return null;
            try
            {
                var info = new SP_DEVINFO_DATA { cbSize = Marshal.SizeOf<SP_DEVINFO_DATA>() };
                Span<byte> power = stackalloc byte[256];
                for (int index = 0; SetupDiEnumDeviceInfo(devices, index, ref info); index++)
                {
                    if (!ContainsHardwareId(devices, ref info, hardwareIdSubstring)) continue;
                    return ReadDevicePropertyRef(devices, ref info, 0x1E, out _, ref MemoryMarshal.GetReference(power), power.Length, out int size)
                        ? DecodeDisplayDevicePowerState(power.Slice(0, size)) : null;
                }
                return null;
            }
            finally { SetupDiDestroyDeviceInfoList(devices); }
        }

        public static int? DecodeDisplayDevicePowerState(ReadOnlySpan<byte> powerData)
        {
            if (powerData.Length < 8) return null;
            uint size = System.Buffers.Binary.BinaryPrimitives.ReadUInt32LittleEndian(powerData);
            if (size < 8 || size > powerData.Length) return null;
            int state = System.Buffers.Binary.BinaryPrimitives.ReadInt32LittleEndian(powerData.Slice(4));
            return state is >= 1 and <= 4 ? state : null;
        }

        /// <summary>
        /// True when NVIDIA is the running display adapter and the Intel or AMD GPU is not.
        /// A BIOS dGPU-only boot leaves the iGPU in Device Manager with Availability Off Line.
        /// </summary>
        public static bool IsDiscreteGpuOnlyDisplay()
        {
            try
            {
                bool integratedRunning = false;
                bool discreteRunning = false;
                using var searcher = new ManagementObjectSearcher("SELECT PNPDeviceID, Availability FROM Win32_VideoController");
                using var results = searcher.Get();
                foreach (ManagementBaseObject item in results)
                {
                    using (item)
                    {
                        string id = (item["PNPDeviceID"] as string ?? "").ToUpperInvariant();
                        bool running = Convert.ToInt32(item["Availability"] ?? 0) == 3;
                        if (id.Contains("VEN_8086") || id.Contains("VEN_1002"))
                            integratedRunning |= running;
                        else if (id.Contains("VEN_10DE"))
                            discreteRunning |= running;
                    }
                }

                if (discreteRunning || integratedRunning)
                    return discreteRunning && !integratedRunning;
            }
            catch (Exception ex)
            {
                AppLogger.Log($"IsDiscreteGpuOnlyDisplay failed: {ex.Message}");
            }

            bool hasIntegrated = HasPresentDisplayDevice("VEN_8086") || HasPresentDisplayDevice("VEN_1002");
            bool hasDiscrete = HasPresentDisplayDevice("VEN_10DE");
            return hasDiscrete && !hasIntegrated;
        }

        public static bool HasPresentDisplayDevice(string hardwareIdSubstring)
        {
            Guid displayGuid = DisplayClassGuid;
            IntPtr devInfoSet = SetupDiGetClassDevs(ref displayGuid, null, IntPtr.Zero, DIGCF_PRESENT);
            if (devInfoSet == IntPtr.Zero || devInfoSet.ToInt64() == -1)
                return false;

            try
            {
                SP_DEVINFO_DATA devInfoData = new SP_DEVINFO_DATA();
                devInfoData.cbSize = Marshal.SizeOf(devInfoData);

                int memberIndex = 0;
                while (SetupDiEnumDeviceInfo(devInfoSet, memberIndex, ref devInfoData))
                {
                    memberIndex++;

                    StringBuilder buffer = new StringBuilder(1000);
                    if (SetupDiGetDeviceRegistryProperty(devInfoSet, ref devInfoData, 1, out _, buffer, buffer.Capacity, out _))
                    {
                        string hwId = buffer.ToString().ToUpperInvariant();
                        if (hwId.Contains(hardwareIdSubstring.ToUpperInvariant()))
                            return true;
                    }
                }
            }
            catch (Exception ex)
            {
                AppLogger.Log($"HasPresentDisplayDevice failed: {ex.Message}");
            }
            finally
            {
                SetupDiDestroyDeviceInfoList(devInfoSet);
            }

            return false;
        }

    }
}
