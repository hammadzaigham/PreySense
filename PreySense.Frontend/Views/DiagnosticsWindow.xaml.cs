using System;
using System.Collections.Generic;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using PreySense.Core.Diagnostics;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;

namespace PreySense.Frontend.Views;

public partial class DiagnosticsWindow : Window
{
    private readonly HardwareDiagnosticsService _diagnosticsService = new();
    private CancellationTokenSource? _loadCts;
    private HardwareDiagnosticsReport? _currentReport;
    private bool _isCollecting;

    private sealed record CapabilityRowItem(
        string Label,
        string StatusText,
        Brush StatusBrush,
        string? Details)
    {
        public bool HasDetails => !string.IsNullOrWhiteSpace(Details);
    }

    public DiagnosticsWindow()
    {
        InitializeComponent();
        Loaded += async (_, _) => await RefreshDiagnosticsAsync();
        Closed += (_, _) =>
        {
            _loadCts?.Cancel();
            _loadCts?.Dispose();
            _loadCts = null;
        };
    }

    private async Task RefreshDiagnosticsAsync()
    {
        if (_isCollecting)
            return;

        _isCollecting = true;
        BtnRefresh.IsEnabled = false;
        BtnCopyReport.IsEnabled = false;
        TextLoading.Visibility = Visibility.Visible;

        _loadCts?.Cancel();
        _loadCts?.Dispose();
        _loadCts = new CancellationTokenSource();
        CancellationToken ct = _loadCts.Token;

        try
        {
            var context = BuildHardwareContext();
            var report = await _diagnosticsService.CollectAsync(context, ct);
            if (ct.IsCancellationRequested || !IsLoaded)
                return;

            _currentReport = report;
            ApplyReport(report);
        }
        catch (OperationCanceledException)
        {
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Diagnostics collection failed: {ex.Message}");
        }
        finally
        {
            _isCollecting = false;
            if (IsLoaded)
            {
                TextLoading.Visibility = Visibility.Collapsed;
                BtnRefresh.IsEnabled = true;
                BtnCopyReport.IsEnabled = _currentReport is not null;
            }
        }
    }

    private DiagnosticHardwareContext? BuildHardwareContext()
    {
        if (DataContext is not MainViewModel vm)
            return null;

        var fanDiag = vm.GetFanControlDiagnostics();
        var lightingSummaries = vm.LightingDevices
            .Select(d => d.Name)
            .Where(n => !string.IsNullOrWhiteSpace(n))
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToArray();

        string? gpuCapSummary = vm.GpuPowerCapState is { } cap
            ? $"{cap.MinimumWatts}–{cap.MaximumWatts} W"
            : null;

        return new DiagnosticHardwareContext
        {
            IsHardwareTuningEnabled = vm.IsHardwareTuningEnabled,
            IsAdapterPowerLimitAvailable = vm.IsAdapterPowerLimitAvailable,
            IsModeGpuPowerTuningAvailable = vm.IsModeGpuPowerTuningAvailable,
            GpuPowerCapSummary = gpuCapSummary,
            IsBiosDiscreteGpuActive = vm.IsBiosDiscreteGpuActive,
            ActiveGpuMuxMode = vm.ActiveGpuMuxMode,
            GpuMuxModeName = vm.GpuMuxModeName,
            NvidiaDisplayDisabled = vm.NvidiaDisplayDisabled,
            IsDdsAvailable = vm.ActiveGpuMuxMode is >= 0 and <= 2 || vm.ShowDdsGpuTiles,
            IsRgbAvailable = vm.HasLightingDevices,
            LightingDeviceSummaries = lightingSummaries,
            FanControlStateSummary = fanDiag.State.ToString(),
            SupportedPerformanceModes = vm.SourceProfileNames,
            RecentDiagnosticMessage = vm.DiagnosticMessage
        };
    }

    private void ApplyReport(HardwareDiagnosticsReport report)
    {
        TextModel.Text = $"{report.Manufacturer} {report.Model}".Trim();
        TextBios.Text = report.BiosVersion;
        TextWindows.Text = report.WindowsVersion;
        TextAppVersion.Text = $"{report.PreySenseVersion} ({report.CommitRevision})";
        TextCpu.Text = report.CpuModel;
        TextGpu.Text = string.Join(", ", report.GpuModels);
        TextDriver.Text = report.DriverStatus;
        TextModes.Text = string.Join(", ", report.SupportedPerformanceModes);

        CapabilitiesList.ItemsSource = report.Capabilities.Select(c => new CapabilityRowItem(
            Label: LocalizeCapabilityLabel(c.Key),
            StatusText: LocalizeStatus(c.Status),
            StatusBrush: ResolveStatusBrush(c.Status),
            Details: c.Details)).ToArray();

        if (report.Failures.Count == 0)
        {
            TextNoFailures.Visibility = Visibility.Visible;
            FailuresList.Visibility = Visibility.Collapsed;
            FailuresList.ItemsSource = null;
        }
        else
        {
            TextNoFailures.Visibility = Visibility.Collapsed;
            FailuresList.Visibility = Visibility.Visible;
            FailuresList.ItemsSource = report.Failures.Select(f => $"• {f}").ToArray();
        }
    }

    private Brush ResolveStatusBrush(DiagnosticCapabilityStatus status)
    {
        string resourceKey = status switch
        {
            DiagnosticCapabilityStatus.Supported => "SuccessTextBrush",
            DiagnosticCapabilityStatus.Unsupported => "TextMutedBrush",
            DiagnosticCapabilityStatus.Unavailable => "WarningTextBrush",
            _ => "TextSecondaryBrush"
        };

        return TryFindResource(resourceKey) as Brush ?? Foreground;
    }

    private static string LocalizeCapabilityLabel(string key) => key switch
    {
        "EmbeddedController" => LocalizationService.Get("Embedded_Controller"),
        "CpuBoostAndPowerLimits" => LocalizationService.Get("CPU_Boost_and_Power_Limits"),
        "GpuPowerLimit" => LocalizationService.Get("GPU_Power_Limit"),
        "AcAdapterPowerLimit" => LocalizationService.Get("AC_Adapter_Power_Limit"),
        "FanControl" => LocalizationService.Get("Fan_Control"),
        "KeyboardLighting" => LocalizationService.Get("Keyboard_Lighting"),
        "BatteryChargeLimit" => LocalizationService.Get("Battery_Charge_Limit"),
        "MuxDds" => LocalizationService.Get("MUX_DDS"),
        _ => key
    };

    private static string LocalizeStatus(DiagnosticCapabilityStatus status) => status switch
    {
        DiagnosticCapabilityStatus.Supported => LocalizationService.Get("Status_Supported"),
        DiagnosticCapabilityStatus.Unsupported => LocalizationService.Get("Status_Unsupported"),
        DiagnosticCapabilityStatus.Unavailable => LocalizationService.Get("Status_Unavailable"),
        _ => LocalizationService.Get("Status_Unknown")
    };

    private async void RefreshButton_Click(object sender, RoutedEventArgs e)
    {
        await RefreshDiagnosticsAsync();
    }

    private async void CopyReportButton_Click(object sender, RoutedEventArgs e)
    {
        if (_currentReport is null)
            return;

        try
        {
            string markdown = HardwareDiagnosticsService.FormatMarkdownReport(_currentReport);
            Clipboard.SetText(markdown);

            IconCopyCheck.Visibility = Visibility.Visible;
            TextCopyReport.Text = LocalizationService.Get("Copied_to_Clipboard");
            await Task.Delay(1600);
            if (IsLoaded)
            {
                IconCopyCheck.Visibility = Visibility.Collapsed;
                TextCopyReport.Text = LocalizationService.Get("Copy_Report");
            }
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Failed to copy diagnostics report: {ex.Message}");
        }
    }
}
