using System.Runtime.InteropServices;
using Microsoft.Win32;

namespace PreySense.Helpers;

public static partial class DisplayManager
{
        private const uint QdcOnlyActivePaths = 0x2;
        private const uint QdcAllPaths = 0x1;
        private const uint DisplayConfigDeviceInfoGetSourceName = 1;
        private const int ErrorSuccess = 0;
        private const int ErrorInsufficientBuffer = 122;
        private const uint ExternalDisplayPort = 10;
        private static string? _builtInPanelPath;
        private static string? _cachedPanelGpuName;
        private static bool _hasCachedPanelGpuName;
        private static int _displayTopologyRevision;

        [StructLayout(LayoutKind.Sequential)]
        private struct Luid { public uint LowPart; public int HighPart; }

        [StructLayout(LayoutKind.Sequential)]
        private struct DisplayConfigPathSourceInfo { public Luid AdapterId; public uint Id; public uint ModeInfoIdx; public uint StatusFlags; }

        [StructLayout(LayoutKind.Sequential)]
        private struct DisplayConfigPathTargetInfo
        {
            public Luid AdapterId; public uint Id; public uint ModeInfoIdx; public uint OutputTechnology;
            public uint Rotation; public uint Scaling; public uint RefreshNumerator; public uint RefreshDenominator;
            public uint ScanLineOrdering; public int TargetAvailable; public uint StatusFlags;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct DisplayConfigPathInfo { public DisplayConfigPathSourceInfo SourceInfo; public DisplayConfigPathTargetInfo TargetInfo; public uint Flags; }

        [StructLayout(LayoutKind.Explicit, Size = 64)]
        private struct DisplayConfigModeInfo { [FieldOffset(0)] public uint InfoType; }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        private struct DisplayConfigSourceDeviceName
        {
            public uint Type; public uint Size; public Luid AdapterId; public uint Id;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string ViewGdiDeviceName;
        }

        [DllImport("user32.dll")]
        private static extern int GetDisplayConfigBufferSizes(uint flags, out uint pathCount, out uint modeCount);

        [DllImport("user32.dll")]
        private static extern int QueryDisplayConfig(uint flags, ref uint pathCount, [Out] DisplayConfigPathInfo[] paths,
            ref uint modeCount, [Out] DisplayConfigModeInfo[] modes, IntPtr currentTopologyId);

        [DllImport("user32.dll")]
        private static extern int DisplayConfigGetDeviceInfo(ref DisplayConfigSourceDeviceName request);

        private const uint DisplayConfigDeviceInfoGetTargetName = 2;
        private const uint DisplayConfigDeviceInfoGetTargetBaseType = 6;

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        private struct DisplayConfigTargetDeviceName
        {
            public uint Type; public uint Size; public Luid AdapterId; public uint Id;
            public uint Flags; public uint OutputTechnology; public ushort EdidManufactureId; public ushort EdidProductCodeId;
            public uint ConnectorInstance;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string MonitorFriendlyDeviceName;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string MonitorDevicePath;
        }

        [DllImport("user32.dll", EntryPoint = "DisplayConfigGetDeviceInfo")]
        private static extern int DisplayConfigGetTargetName(ref DisplayConfigTargetDeviceName request);

        [StructLayout(LayoutKind.Sequential)]
        private struct DisplayConfigTargetBaseType
        {
            public uint Type;
            public uint Size;
            public Luid AdapterId;
            public uint Id;
            public uint OutputTechnology;
        }

        [DllImport("user32.dll", EntryPoint = "DisplayConfigGetDeviceInfo")]
        private static extern int DisplayConfigGetTargetBaseType(ref DisplayConfigTargetBaseType request);

        public static string? TryGetCachedInternalDisplayGpuName()
        {
            lock (PrimaryGpuNameGate)
                return _cachedPanelGpuName;
        }

        public static string? GetInternalDisplayGpuName()
        {
            int revision;
            lock (PrimaryGpuNameGate)
            {
                if (_hasCachedPanelGpuName) return _cachedPanelGpuName;
                revision = _displayTopologyRevision;
            }

            string? gpu = QueryInternalDisplayGpuName();
            lock (PrimaryGpuNameGate)
            {
                if (revision != _displayTopologyRevision) return gpu;
                _hasCachedPanelGpuName = true;
                return _cachedPanelGpuName = gpu;
            }
        }

        private static string? QueryInternalDisplayGpuName()
        {
            string? source = GetBuiltInPanelDeviceName();
            if (source is null) return null;
            return ReadDisplaySource(source).Name;
        }

        private static (string? Name, bool Primary) ReadDisplaySource(string source)
        {
            for (uint index = 0; ; index++)
            {
                var device = new DISPLAY_DEVICE { cb = Marshal.SizeOf<DISPLAY_DEVICE>() };
                if (!EnumDisplayDevices(null, index, ref device, 0)) return default;
                if (string.Equals(device.DeviceName, source, StringComparison.OrdinalIgnoreCase))
                    return (device.DeviceString?.Trim(), (device.StateFlags & 4) != 0);
            }
        }

        internal readonly record struct PanelRoute(string? Source, uint Technology, uint BaseTechnology, string? DevicePath)
        {
            public string? FriendlyName { get; init; }
            public ulong SourceAdapter { get; init; }
            public uint SourceId { get; init; }
            public ulong TargetAdapter { get; init; }
            public uint TargetId { get; init; }
            public bool TargetAvailable { get; init; }
        }

        private static ulong AdapterKey(Luid adapter) => ((ulong)(uint)adapter.HighPart << 32) | adapter.LowPart;

        internal static string? SelectInternalSource(IReadOnlyList<PanelRoute> routes, ref string? knownPanelPath)
        {
            var embedded = routes.Where(IsEmbeddedRoute).ToArray();
            if (embedded.Length > 1)
                return null;
            if (embedded is [var panel] && !string.IsNullOrWhiteSpace(panel.DevicePath))
                Volatile.Write(ref knownPanelPath, panel.DevicePath);

            string? known = Volatile.Read(ref knownPanelPath);
            var candidates = embedded.Length > 0 ? embedded : routes.Where(route =>
                route.Technology == ExternalDisplayPort && known is not null &&
                string.Equals(route.DevicePath, known, StringComparison.OrdinalIgnoreCase)).ToArray();
            if (candidates is not [var candidate] || string.IsNullOrWhiteSpace(candidate.Source))
                return null;

            // A cloned source also drives another target. Changing it would affect both panels.
            return routes.Count(route => string.Equals(route.Source, candidate.Source,
                StringComparison.OrdinalIgnoreCase)) == 1 ? candidate.Source : null;
        }

        private static bool IsEmbedded(uint technology) => technology is 0x80000000u or 6u or 11u or 13u;

        private static string? GetBuiltInPanelDeviceName()
            => GetBuiltInPanelDeviceName(ReadPanelRoutes());

        private static string? GetBuiltInPanelDeviceName(IReadOnlyList<PanelRoute> active)
        {
            string? direct = SelectInternalSource(active, ref _builtInPanelPath);
            if (direct is not null || active.Any(IsEmbeddedRoute) || !active.Any(route => route.Technology == ExternalDisplayPort))
                return direct;

            // NVIDIA may report the same laptop panel as external DisplayPort, even in the
            // target's base technology. Only accept a base EDID match to a distinct embedded
            // CCD target. Inactive targets establish that association even at cold startup.
            return SelectInternalAlias(active, ReadPanelRoutes(includeInactive: true), ReadMonitorEdid);
        }

        internal static string? SelectInternalAlias(IReadOnlyList<PanelRoute> active,
            IReadOnlyList<PanelRoute> all, Func<string, string?> readEdid)
        {
            var references = all.Where(IsEmbeddedRoute).Select(route => route.DevicePath)
                .Where(path => !string.IsNullOrWhiteSpace(path)).Distinct(StringComparer.OrdinalIgnoreCase).ToArray();
            if (references is not [var reference] || readEdid(reference!) is not { } embeddedEdid) return null;

            PanelRoute? candidate = null;
            foreach (var route in active)
            {
                if (string.IsNullOrWhiteSpace(route.DevicePath) || readEdid(route.DevicePath) is not { } edid)
                    return null;
                if (!string.Equals(edid, embeddedEdid, StringComparison.Ordinal)) continue;
                if (candidate.HasValue || route.Technology != ExternalDisplayPort) return null;
                candidate = route;
            }

            return candidate is { Source: { Length: > 0 } source } && active.Count(route =>
                string.Equals(route.Source, source, StringComparison.OrdinalIgnoreCase)) == 1 ? source : null;
        }

        private static bool IsEmbeddedRoute(PanelRoute route) => IsEmbedded(route.Technology) ||
            (route.Technology == ExternalDisplayPort && IsEmbedded(route.BaseTechnology));

        private static string? ReadMonitorEdid(string path)
        {
            if (!path.StartsWith(@"\\?\DISPLAY#", StringComparison.OrdinalIgnoreCase)) return null;
            int classSeparator = path.LastIndexOf("#{", StringComparison.Ordinal);
            if (classSeparator <= 4) return null;
            string instance = path[4..classSeparator].Replace('#', '\\');
            try
            {
                using var key = Registry.LocalMachine.OpenSubKey($@"SYSTEM\CurrentControlSet\Enum\{instance}\Device Parameters");
                if (key?.GetValue("EDID") is not byte[] edid || edid.Length < 128 ||
                    !edid.AsSpan(0, 8).SequenceEqual(new byte[] { 0, 255, 255, 255, 255, 255, 255, 0 }))
                    return null;
                // MUX routes can expose different extension blocks for the same panel.
                // The last two base-block bytes count extensions and checksum the block.
                return Convert.ToHexString(edid.AsSpan(0, 126));
            }
            catch (Exception ex) when (ex is System.Security.SecurityException or UnauthorizedAccessException or System.IO.IOException)
            {
                return null;
            }
        }

        internal static IReadOnlyList<PanelRoute> ReadPanelRoutes(bool includeInactive = false)
        {
            uint flags = includeInactive ? QdcAllPaths : QdcOnlyActivePaths;
            for (int attempt = 0; attempt < 4; attempt++)
            {
                if (GetDisplayConfigBufferSizes(flags, out uint count, out uint modeCount) != ErrorSuccess)
                    return [];
                var paths = new DisplayConfigPathInfo[count];
                var modes = new DisplayConfigModeInfo[modeCount];
                int result = QueryDisplayConfig(flags, ref count, paths, ref modeCount, modes, IntPtr.Zero);
                if (result == ErrorInsufficientBuffer)
                    continue;
                if (result != ErrorSuccess)
                    return [];

                var routes = new PanelRoute[count];
                for (int i = 0; i < count; i++)
                {
                    var path = paths[i];
                    var source = new DisplayConfigSourceDeviceName
                    {
                        Type = DisplayConfigDeviceInfoGetSourceName,
                        Size = (uint)Marshal.SizeOf<DisplayConfigSourceDeviceName>(),
                        AdapterId = path.SourceInfo.AdapterId,
                        Id = path.SourceInfo.Id
                    };
                    // A failed source-name query can hide a clone of the same source.
                    if ((DisplayConfigGetDeviceInfo(ref source) != ErrorSuccess || string.IsNullOrEmpty(source.ViewGdiDeviceName)) && !includeInactive)
                        return [];

                    uint technology = path.TargetInfo.OutputTechnology;
                    var target = new DisplayConfigTargetDeviceName
                    {
                        Type = DisplayConfigDeviceInfoGetTargetName,
                        Size = (uint)Marshal.SizeOf<DisplayConfigTargetDeviceName>(),
                        AdapterId = path.TargetInfo.AdapterId,
                        Id = path.TargetInfo.Id
                    };
                    var baseType = new DisplayConfigTargetBaseType
                    {
                        Type = DisplayConfigDeviceInfoGetTargetBaseType,
                        Size = (uint)Marshal.SizeOf<DisplayConfigTargetBaseType>(),
                        AdapterId = target.AdapterId,
                        Id = target.Id
                    };
                    uint baseTechnology = technology == ExternalDisplayPort &&
                        DisplayConfigGetTargetBaseType(ref baseType) == ErrorSuccess ? baseType.OutputTechnology : technology;
                    bool targetNamed = DisplayConfigGetTargetName(ref target) == ErrorSuccess;
                    routes[i] = new PanelRoute(source.ViewGdiDeviceName, technology, baseTechnology,
                        targetNamed ? target.MonitorDevicePath : null)
                    {
                        FriendlyName = targetNamed ? target.MonitorFriendlyDeviceName : null,
                        SourceAdapter = AdapterKey(path.SourceInfo.AdapterId),
                        SourceId = path.SourceInfo.Id,
                        TargetAdapter = AdapterKey(path.TargetInfo.AdapterId),
                        TargetId = path.TargetInfo.Id,
                        TargetAvailable = path.TargetInfo.TargetAvailable != 0
                    };
                }
                return routes;
            }
            return [];
        }
}
