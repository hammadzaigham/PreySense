using System.Runtime.InteropServices;

namespace PreySense.Helpers;

public sealed record DisplayRouteBinding(string MonitorPath, ulong SourceAdapter, uint SourceId,
    string SourceName, ulong TargetAdapter, uint TargetId)
{
    internal DisplayManager.DEVMODE? Mode { get; init; }
}

public enum DisplayWriteBlock { None, IdentityUnavailable, SharedSource, ModeUnavailable }

public sealed record DisplayTarget(DisplayRouteBinding? Binding, string? Name, bool IsInternal, string? GpuName,
    bool IsPrimary, int CurrentRate, IReadOnlyList<int> CompatibleRates, DisplayWriteBlock WriteBlock)
{
    public override string ToString() => Name ?? string.Empty;
}

public static partial class DisplayManager
{
    public static IReadOnlyList<DisplayTarget> ReadDisplayTargets()
    {
        int revision;
        lock (PrimaryGpuNameGate) revision = _displayTopologyRevision;
        var routes = ReadPanelRoutes();
        string? internalSource = GetBuiltInPanelDeviceName(routes);
        var sourceModes = new Dictionary<string, (DEVMODE Mode, IReadOnlyList<int> Rates)>(StringComparer.OrdinalIgnoreCase);
        var targets = routes.Select(route =>
        {
            string source = route.Source!;
            var (gpu, primary) = ReadDisplaySource(source);
            bool internalPanel = IsEmbeddedRoute(route) ||
                string.Equals(internalSource, source, StringComparison.OrdinalIgnoreCase);
            if (!sourceModes.TryGetValue(source, out var sourceMode))
            {
                var compatible = TryReadSourceMode(source, out var mode)
                    ? GetSupportedRefreshRatesForDevice(source, mode) : [];
                sourceMode = (mode, compatible.AsReadOnly());
                sourceModes.Add(source, sourceMode);
            }
            var binding = route.DevicePath is { Length: > 0 } path
                ? new DisplayRouteBinding(path, route.SourceAdapter, route.SourceId, source, route.TargetAdapter, route.TargetId)
                    { Mode = sourceMode.Mode }
                : null;
            int current = sourceMode.Mode.dmDisplayFrequency;
            var rates = sourceMode.Rates;
            var block = HasSharedSource(routes, route) ? DisplayWriteBlock.SharedSource
                : binding is null || !IsExclusiveBinding(routes, binding) ? DisplayWriteBlock.IdentityUnavailable
                : current < 2 || rates.Count == 0 ? DisplayWriteBlock.ModeUnavailable
                : DisplayWriteBlock.None;
            string? name = route.FriendlyName?.Trim();
            if (string.IsNullOrEmpty(name) || name.StartsWith(@"\\.\DISPLAY", StringComparison.OrdinalIgnoreCase))
                name = null;
            return new DisplayTarget(binding, name,
                internalPanel, gpu, primary, current, rates, block);
        }).ToArray();

        if (internalSource is not null && targets.FirstOrDefault(t => t.IsInternal)?.GpuName is { Length: > 0 } gpuName)
        {
            lock (PrimaryGpuNameGate)
            {
                if (revision == _displayTopologyRevision)
                {
                    _cachedPanelGpuName = gpuName;
                    _hasCachedPanelGpuName = true;
                }
            }
        }
        return targets;
    }

    private static bool HasSharedSource(IReadOnlyList<PanelRoute> routes, PanelRoute candidate) =>
        routes.Count(route => (route.SourceAdapter == candidate.SourceAdapter && route.SourceId == candidate.SourceId) ||
            string.Equals(route.Source, candidate.Source, StringComparison.OrdinalIgnoreCase)) > 1;

    internal static bool IsExclusiveBinding(IReadOnlyList<PanelRoute> routes, DisplayRouteBinding binding)
    {
        var targets = routes.Where(route => string.Equals(route.DevicePath, binding.MonitorPath,
            StringComparison.OrdinalIgnoreCase)).ToArray();
        return targets is [var route] && route.TargetAvailable &&
            route.SourceAdapter == binding.SourceAdapter && route.SourceId == binding.SourceId &&
            route.TargetAdapter == binding.TargetAdapter && route.TargetId == binding.TargetId &&
            string.Equals(route.Source, binding.SourceName, StringComparison.OrdinalIgnoreCase) &&
            !HasSharedSource(routes, route);
    }

    public static int ReadBoundDisplayRate(DisplayRouteBinding binding) =>
        IsExclusiveBinding(ReadPanelRoutes(), binding) && TryReadSourceMode(binding.SourceName, out var mode) &&
        binding.Mode is { } expected && IsSameDisplayMode(expected, mode) ? mode.dmDisplayFrequency : 0;

    public static bool SetBoundDisplayRate(DisplayRouteBinding binding, int hz, int expectedCurrentRate)
    {
        bool Validate(string source) => expectedCurrentRate > 1 && binding.Mode is { } expected &&
            TryReadSourceMode(source, out var mode) && mode.dmDisplayFrequency == expectedCurrentRate &&
            IsSameDisplayMode(expected, mode) &&
            IsExclusiveBinding(ReadPanelRoutes(), binding);
        return Validate(binding.SourceName) && SetRefreshRateForSource(binding.SourceName, hz, Validate);
    }

    private static bool TryReadSourceMode(string source, out DEVMODE mode)
    {
        mode = new DEVMODE { dmSize = (short)Marshal.SizeOf<DEVMODE>() };
        return EnumDisplaySettings(source, -1, ref mode) && mode.dmDisplayFrequency > 1;
    }
}
