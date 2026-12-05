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
    [ObservableProperty] private bool _showDashboardSingleDisplayName;
    [ObservableProperty] private string? _dashboardSingleDisplayName;

    private IReadOnlyList<DisplayTarget>? ReadDashboardDisplayTargets() =>
        _hw is ProductionHardwareService ? DisplayManager.ReadDisplayTargets() : null;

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

    private void SyncDashboardDisplayTargets(DisplayTarget? selection)
    {
        if (_displayTargets is null) return;
        if (!DashboardDisplays.SequenceEqual(_displayTargets)) DashboardDisplays = _displayTargets;
        DashboardDisplay = selection is null ? null : DashboardDisplays.FirstOrDefault(target =>
            target.Binding is not null && target.Binding == selection.Binding) ?? selection;
        ShowDashboardDisplaySelector = DashboardDisplays.Count > 1;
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
        ShowDashboardSingleDisplayName = DashboardDisplays.Count == 1;
        DashboardSingleDisplayName = ShowDashboardSingleDisplayName ? selection?.Name : null;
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
