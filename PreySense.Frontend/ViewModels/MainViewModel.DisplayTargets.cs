using System.Collections.Generic;
using System.Linq;
using System.Threading.Tasks;
using CommunityToolkit.Mvvm.ComponentModel;
using PreySense.Frontend.Services;
using PreySense.Helpers;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private IReadOnlyList<DisplayTarget>? _displayTargets;
    private string? _preferredDisplayPath;
    [ObservableProperty] private IReadOnlyList<DisplayTarget> _dashboardDisplays = [];
    [ObservableProperty] private DisplayTarget? _dashboardDisplay;
    [ObservableProperty] private bool _showDashboardDisplaySelector;
    [ObservableProperty] private bool _showDashboardAutoRefresh = true;
    [ObservableProperty] private bool _canPreviewDashboardRefreshRate = true;
    [ObservableProperty] private string? _dashboardDisplayStatus;
    [ObservableProperty] private string? _dashboardDisplayGpu;
    [ObservableProperty] private bool _showDashboardDisplayStatus;

    private IReadOnlyList<DisplayTarget>? ReadDashboardDisplayTargets() =>
        _hw is ProductionHardwareService ? DisplayManager.ReadDisplayTargets() : null;

    internal static DisplayTarget? VerifiedPanelSnapshot(IReadOnlyList<DisplayTarget>? targets)
    {
        if (targets is null) return null;
        DisplayTarget? panel = null;
        foreach (var target in targets)
        {
            if (!target.IsInternal) continue;
            if (panel is not null || target.Binding is null || target.WriteBlock != DisplayWriteBlock.None ||
                target.CurrentRate <= 1 || !target.CompatibleRates.Contains(target.CurrentRate)) return null;
            panel = target;
        }
        return panel;
    }

    // Read-only presentation. Preview, revert and automatic changes validate fresh routes separately.
    private (List<int>? supportedRates, int currentRate, IReadOnlyList<DisplayTarget>? targets, string? panelGpu)
        ReadDashboardDisplaySnapshot(bool retry)
    {
        var targets = ReadDashboardDisplayTargets();
        if (VerifiedPanelSnapshot(targets) is { } panel)
            return (panel.CompatibleRates.ToList(), panel.CurrentRate, targets, panel.GpuName);

        List<int>? rates = null;
        int current = 0;
        try
        {
            (rates, current) = retry ? ReadRefreshRateOptionsWithRetry()
                : (_hw.GetSupportedRefreshRates(), _hw.GetDisplayRefreshRate());
            // A panel can appear during a MUX transition. Don't keep a pre-transition target list.
            if (targets is not null && current > 1) targets = ReadDashboardDisplayTargets();
        }
        catch (System.Exception ex)
        {
            AppLogger.Error($"Display refresh rate read failed: {ex.Message}");
        }
        return (rates, current, targets, targets is null ? null : DisplayManager.GetInternalDisplayGpuName());
    }

    private DisplayTarget? ResolveDashboardDisplay()
    {
        var targets = _displayTargets;
        if (targets is null || targets.Count == 0) return null;
        return targets.FirstOrDefault(target => _preferredDisplayPath is not null &&
                   string.Equals(target.Binding?.MonitorPath, _preferredDisplayPath, System.StringComparison.OrdinalIgnoreCase))
            ?? targets.FirstOrDefault(target => target.IsInternal)
            ?? targets.FirstOrDefault(target => target.IsPrimary)
            ?? targets[0];
    }

    internal void SelectDashboardDisplay(DisplayTarget? target)
    {
        if (!_refreshRateUiActive || target is null || !DashboardDisplays.Contains(target)) return;
        _preferredDisplayPath = target.Binding?.MonitorPath;
        // Unidentified rows can be inspected, but their selection cannot be retained across refresh.
        DashboardDisplay = target;
        SyncRefreshRateUiFromAuthoritative(target);
    }

    internal DisplayTarget? ActiveDisplayTarget => DashboardDisplay ?? ResolveDashboardDisplay();

    internal void ApplyDisplayTargetsSnapshot(IReadOnlyList<DisplayTarget>? targets)
    {
        _displayTargets = targets;
        if (!_refreshRateUiActive)
        {
            _refreshRateUiDeferred = true;
            return;
        }
        SyncRefreshRateUiFromAuthoritative();
    }

    internal static bool AreDisplayTargetsEqual(DisplayTarget? a, DisplayTarget? b)
    {
        if (ReferenceEquals(a, b)) return true;
        if (a is null || b is null) return false;
        return a.Binding == b.Binding
            && string.Equals(a.Name, b.Name, System.StringComparison.Ordinal)
            && a.IsInternal == b.IsInternal
            && string.Equals(a.GpuName, b.GpuName, System.StringComparison.Ordinal)
            && a.IsPrimary == b.IsPrimary
            && a.CurrentRate == b.CurrentRate
            && a.WriteBlock == b.WriteBlock
            && a.CompatibleRates.SequenceEqual(b.CompatibleRates);
    }

    internal static bool AreDisplayTargetListsEqual(IReadOnlyList<DisplayTarget> a, IReadOnlyList<DisplayTarget> b)
    {
        if (ReferenceEquals(a, b)) return true;
        if (a.Count != b.Count) return false;
        for (int i = 0; i < a.Count; i++)
        {
            if (!AreDisplayTargetsEqual(a[i], b[i])) return false;
        }
        return true;
    }

    private void SyncDashboardDisplayTargets(DisplayTarget? selection)
    {
        if (_displayTargets is null) return;
        bool multiDisplay = _displayTargets.Count > 1;
        ShowDashboardDisplaySelector = multiDisplay;

        if (!multiDisplay)
        {
            if (DashboardDisplays.Count != 0) DashboardDisplays = [];
            if (DashboardDisplay is not null) DashboardDisplay = null;
        }
        else
        {
            if (!AreDisplayTargetListsEqual(DashboardDisplays, _displayTargets))
                DashboardDisplays = _displayTargets;

            var matched = selection is null ? null : DashboardDisplays.FirstOrDefault(target =>
                target.Binding is not null && target.Binding == selection.Binding) ?? selection;
            if (!AreDisplayTargetsEqual(DashboardDisplay, matched))
                DashboardDisplay = matched;
        }
        ShowDashboardAutoRefresh = selection?.IsInternal == true;
        CanPreviewDashboardRefreshRate = selection?.WriteBlock == DisplayWriteBlock.None;
        DashboardDisplayGpu = selection?.GpuName ?? "—";
        DashboardDisplayStatus = selection?.WriteBlock switch
        {
            DisplayWriteBlock.None => null,
            DisplayWriteBlock.SharedSource => LocalizationService.Get("Display_SharedSource"),
            DisplayWriteBlock.IdentityUnavailable => LocalizationService.Get("Display_IdentityUnavailable"),
            _ => LocalizationService.Get("Display_RatesUnavailable")
        };
        ShowDashboardDisplayStatus = DashboardDisplayStatus is not null;
    }

    private void UpdateBoundRate(DisplayRouteBinding binding, int rate)
    {
        if (rate > 0 && _displayTargets is { } targets)
            _displayTargets = targets.Select(target => target.Binding == binding
                ? target with { CurrentRate = rate }
                : target).ToArray();
        if (_refreshRateUiActive) SyncRefreshRateUiFromAuthoritative();
        else _refreshRateUiDeferred = true;
        TriggerDisplayStateRefresh();
    }

    private async Task PreviewBoundRefreshRateAsync(DisplayTarget target, int hz, System.TimeSpan timeout)
    {
        if (target.Binding is not { } binding || target.WriteBlock != DisplayWriteBlock.None ||
            !target.CompatibleRates.Contains(hz) || hz == target.CurrentRate) return;
        var result = await Task.Run(() =>
        {
            bool applied = DisplayManager.SetBoundDisplayRate(binding, hz, target.CurrentRate);
            return (applied, actual: DisplayManager.ReadBoundDisplayRate(binding));
        });

        if (result.applied)
        {
            var preview = new RefreshRatePreview(target.CurrentRate, hz, binding, External: !target.IsInternal);
            _refreshRatePreview = preview;
            HasPendingRefreshRate = true;
            _ = RevertRefreshRateAfterDelayAsync(preview, timeout);
        }
        if (_disposed) return;
        if (!result.applied || result.actual != hz)
            DiagnosticMessage = LocalizationService.Get("Display_ChangeUnconfirmed");
        UpdateBoundRate(binding, result.actual);
    }
}
