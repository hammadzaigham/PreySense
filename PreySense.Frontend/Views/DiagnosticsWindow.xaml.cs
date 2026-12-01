using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using PreySense.Core.Configuration;
using PreySense.Core.Diagnostics;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Frontend.Views;

public partial class DiagnosticsWindow : Window
{
    public static readonly DependencyProperty IsDebugLoggingEnabledProperty = DependencyProperty.Register(
        nameof(IsDebugLoggingEnabled),
        typeof(bool),
        typeof(DiagnosticsWindow),
        new PropertyMetadata(false, OnIsDebugLoggingEnabledChanged));

    private readonly HardwareDiagnosticsService _diagnosticsService = new();
    private CancellationTokenSource? _loadCts;
    private HardwareDiagnosticsReport? _currentReport;
    private MainViewModel? _subscribedVm;
    private bool _isCollecting;
    private bool _refreshPending;
    private bool _isSyncingConfig;

    public bool IsDebugLoggingEnabled
    {
        get => (bool)GetValue(IsDebugLoggingEnabledProperty);
        set => SetValue(IsDebugLoggingEnabledProperty, value);
    }

    private static void OnIsDebugLoggingEnabledChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        var window = (DiagnosticsWindow)d;
        if (window._isSyncingConfig)
            return;

        bool enabled = (bool)e.NewValue;
        AppLogger.SetDebugLogging(enabled);
        AppLogger.Info($"Debug logging {(enabled ? "enabled" : "disabled")}.");
        try
        {
            ConfigurationService.Instance.Update(cfg => cfg.General.DebugLogging = enabled);
        }
        catch (Exception ex)
        {
            AppLogger.Error("Failed to persist debug logging preference", ex);
        }
    }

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
        SyncDebugLoggingFromConfig();
        DataContextChanged += (_, _) => UpdateVmSubscription();
        Loaded += async (_, _) =>
        {
            UpdateVmSubscription();
            SyncDebugLoggingFromConfig();
            await RefreshDiagnosticsAsync();
        };
        Closed += (_, _) =>
        {
            UnsubscribeVm();
            _loadCts?.Cancel();
            _loadCts?.Dispose();
            _loadCts = null;
        };
    }

    private void UpdateVmSubscription()
    {
        if (ReferenceEquals(_subscribedVm, DataContext))
            return;

        UnsubscribeVm();
        if (DataContext is MainViewModel vm)
        {
            _subscribedVm = vm;
            _subscribedVm.PropertyChanged += OnVmPropertyChanged;
        }
    }

    private void UnsubscribeVm()
    {
        if (_subscribedVm is not null)
        {
            _subscribedVm.PropertyChanged -= OnVmPropertyChanged;
            _subscribedVm = null;
        }
    }

    private void OnVmPropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (!IsLoaded)
            return;

        if (e.PropertyName is nameof(MainViewModel.KeyboardLightingCapabilityState)
            or nameof(MainViewModel.IsGpuDetectionPending)
            or nameof(MainViewModel.GpuCapabilities)
            or nameof(MainViewModel.SupportedPowerModes)
            or nameof(MainViewModel.SourceProfileNames))
        {
            _ = Dispatcher.InvokeAsync(async () =>
            {
                if (IsLoaded)
                    await RefreshDiagnosticsAsync();
            });
        }
    }

    private void SyncDebugLoggingFromConfig()
    {
        _isSyncingConfig = true;
        try
        {
            IsDebugLoggingEnabled = ConfigurationService.Instance.GetCurrent().General.DebugLogging;
        }
        catch
        {
            IsDebugLoggingEnabled = AppLogger.IsDebugEnabled;
        }
        finally
        {
            _isSyncingConfig = false;
        }
    }

    private async Task RefreshDiagnosticsAsync()
    {
        if (_isCollecting)
        {
            _refreshPending = true;
            return;
        }

        _isCollecting = true;
        _refreshPending = false;
        BtnCopyReport.IsEnabled = _currentReport is not null;
        TextLoading.Visibility = Visibility.Visible;

        _loadCts?.Cancel();
        _loadCts?.Dispose();
        _loadCts = new CancellationTokenSource();
        CancellationToken ct = _loadCts.Token;

        try
        {
            if (DataContext is MainViewModel vm)
                await vm.EnsureFanCapabilitiesProbedAsync();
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
                BtnCopyReport.IsEnabled = _currentReport is not null;
                if (_refreshPending)
                {
                    _refreshPending = false;
                    _ = RefreshDiagnosticsAsync();
                }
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
            IsDdsAvailable = vm.IsDdsHardwareSupported ?? (vm.ActiveGpuMuxMode is >= 0 and <= 2 || vm.ShowDdsGpuTiles),
            IsGpuDetectionPending = vm.IsGpuDetectionPending,
            IsDdsHardwareSupported = vm.IsDdsHardwareSupported,
            IsBiosMuxHardwareSupported = vm.IsBiosMuxHardwareSupported,
            GpuDiagnosticsSummary = vm.GpuCapabilities.DiagnosticsSummary,
            KeyboardLightingCapabilityState = vm.KeyboardLightingCapabilityState,
            IsRgbAvailable = vm.KeyboardLightingCapabilityState switch
            {
                CapabilitySupportState.Supported => true,
                CapabilitySupportState.Unsupported => false,
                _ => null
            },
            LightingDeviceSummaries = lightingSummaries,
            FanControlStateSummary = fanDiag.State.ToString(),
            FanControlDetailsSummary =
                $"{fanDiag.State}; backend={fanDiag.Backend}; mechanisms=[{fanDiag.SupportedMechanisms}]; " +
                $"ref={fanDiag.FactoryReferenceSource}; model={fanDiag.DetectedModel}; bios={fanDiag.DetectedBiosVersion}; ec={fanDiag.DetectedEcVersion}; " +
                $"variant={fanDiag.TableVariant}; fwMax={fanDiag.FirmwareMaxCpuRpm?.ToString() ?? "—"}/{fanDiag.FirmwareMaxGpuRpm?.ToString() ?? "—"}; " +
                $"measuredMax={fanDiag.MeasuredMaxCpuRpm?.ToString() ?? "—"}/{fanDiag.MeasuredMaxGpuRpm?.ToString() ?? "—"}; " +
                $"calibration={fanDiag.CalibrationStatus}; rpmEditor={fanDiag.RpmEditorAvailable}; " +
                $"coolBoost={(fanDiag.CoolBoostSupported ? (fanDiag.CoolBoostEnabled == true ? "On" : "Off") : "Unsupported")}; " +
                $"nativeTable={fanDiag.NativeFanTableSupported}",
            SupportedPerformanceModes = vm.SourceProfileNames.Count > 0
                ? vm.SourceProfileNames
                : ProfileManager.BuildProfileNames(vm.SupportedPowerModes),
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

    private void OpenLogsButton_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            string logDir = AppLogger.LogDirectory;
            Directory.CreateDirectory(logDir);
            Process.Start(new ProcessStartInfo
            {
                FileName = logDir,
                UseShellExecute = true
            });
        }
        catch (Exception ex)
        {
            AppLogger.Error("Failed to open logs directory", ex);
        }
    }

    private async void ClearLogsButton_Click(object sender, RoutedEventArgs e)
    {
        var confirm = new CustomModalDialog
        {
            Owner = this,
            HeaderSubtitle = LocalizationService.Get("Clear_Logs"),
            Message = LocalizationService.Get("Clear_all_log_files_question"),
            ConfirmText = LocalizationService.Get("Clear"),
            CancelText = LocalizationService.Get("Cancel"),
            ShowCancelButton = true
        };
        if (confirm.ShowDialog() != true)
            return;

        AppLogger.Clear();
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

            IconCopy.Visibility = Visibility.Collapsed;
            IconCopyCheck.Visibility = Visibility.Visible;
            TextCopyReport.Text = LocalizationService.Get("Copied_to_Clipboard");
            await Task.Delay(1600);
            if (IsLoaded)
            {
                IconCopyCheck.Visibility = Visibility.Collapsed;
                IconCopy.Visibility = Visibility.Visible;
                TextCopyReport.Text = LocalizationService.Get("Copy_Report");
            }
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Failed to copy diagnostics report: {ex.Message}");
        }
    }
}
