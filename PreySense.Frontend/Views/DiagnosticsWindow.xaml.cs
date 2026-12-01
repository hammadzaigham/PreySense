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

    private sealed record DiagnosticRowItem(string Label, string Value);

    public DiagnosticsWindow()
    {
        InitializeComponent();
        MaxHeight = Math.Max(420, SystemParameters.WorkArea.Height - 48);
        SyncDebugLoggingFromConfig();
        DataContextChanged += (_, _) => UpdateVmSubscription();
        Loaded += async (_, _) =>
        {
            MaxHeight = Math.Max(420, SystemParameters.WorkArea.Height - 48);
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

    private async void RefreshButton_Click(object sender, RoutedEventArgs e) =>
        await RefreshDiagnosticsAsync();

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
        var modeStates = new (string Name, PreySense.Gpu.GpuModeState State)[]
        {
            ("Auto", vm.GpuCapabilities.Auto),
            ("iGPU Only", vm.GpuCapabilities.IgpuOnly),
            ("Optimus", vm.GpuCapabilities.Optimus),
            ("Advanced Optimus", vm.GpuCapabilities.AdvancedOptimus),
            ("dGPU Only", vm.GpuCapabilities.DgpuOnly)
        };
        string? availableModes = string.Join(", ", modeStates
            .Where(m => m.State.Availability != PreySense.Gpu.GpuModeAvailability.Unsupported)
            .Select(m => m.Name));
        if (string.IsNullOrWhiteSpace(availableModes)) availableModes = null;

        // Authoritative configured keyboard brightness based on active lighting mode (Mode vs per-key vs four-zone).
        var cfg = ConfigurationService.Instance.GetCurrent();
        bool isMode = string.Equals(vm.LightingEffectTag, "MODE", StringComparison.OrdinalIgnoreCase)
            || string.Equals(vm.LightingEffectTag, "HW:Mode", StringComparison.OrdinalIgnoreCase);
        int authoritativeBri = isMode ? vm.ModeLightingBrightness : vm.RgbBrightness;
        string briSourceLabel = isMode ? "Mode Lighting" : "Keyboard Lighting";
        var kbdDev = vm.LightingDevices.FirstOrDefault(d => string.Equals(d.Kind, "Keyboard", StringComparison.OrdinalIgnoreCase));
        if (kbdDev?.HasNamedKeys == true && cfg.Lighting.Devices.TryGetValue(kbdDev.Id, out var devCfg))
        {
            if (PreySense.Rgb.ModeKeyLighting.IsFollowMode(devCfg.Mode))
            {
                authoritativeBri = vm.ModeLightingBrightness;
                briSourceLabel = "Mode Lighting (Per-Key)";
            }
            else
            {
                authoritativeBri = devCfg.Brightness;
                briSourceLabel = "Per-Key Profile";
            }
        }

        string coolingVariantConcise = string.IsNullOrWhiteSpace(fanDiag.TableVariant)
            ? "Unknown"
            : $"{fanDiag.TableVariant} ({fanDiag.FactoryReferenceSource})";

        return new DiagnosticHardwareContext
        {
            IsHardwareTuningEnabled = vm.IsHardwareTuningEnabled,
            ActivePerformanceMode = vm.ActivePowerMode switch
            {
                0x00 => "Quiet",
                0x01 => "Balanced",
                0x04 => "Performance",
                0x05 => "Turbo",
                0x06 => "Eco",
                _ => $"Mode 0x{vm.ActivePowerMode:X2}"
            },
            PowerSource = vm.IsAcConnected ? "AC" : "Battery",
            ConfiguredPl1Watts = vm.Pl1Watts > 0 ? vm.Pl1Watts : null,
            ConfiguredPl2Watts = vm.Pl2Watts > 0 ? vm.Pl2Watts : null,
            ConfiguredTauSeconds = vm.TauSeconds > 0 ? vm.TauSeconds : null,
            SupportedPl1Range = $"5–{PreySense.Core.Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts} W (Software)",
            SupportedPl2Range = $"5–{PreySense.Core.Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts} W (Software)",
            SupportedTauRange = $"1–{PreySense.Core.Driver.CpuPowerLimitConfiguration.InfiniteTauSliderValue} s (Software)",
            FactoryModeLimitsSummary = "Eco 25/25 W, Quiet 40/50 W, Balanced 55/55 W, Performance 70/90 W, Turbo 90/160 W",
            IsAdapterPowerLimitAvailable = vm.IsAdapterPowerLimitAvailable,
            ConfiguredAdapterLimitWatts = cfg.Tuning.AdapterPowerLimitWatts,
            IsModeGpuPowerTuningAvailable = vm.IsModeGpuPowerTuningAvailable,
            GpuPowerCapSummary = gpuCapSummary,
            FactoryGpuPowerLimitWatts = vm.GpuPowerCapState?.UnoverriddenBaselineMilliwatts is int baseMw ? baseMw / 1000 : null,
            ConfiguredGpuPowerLimitWatts = vm.GpuPowerCapState?.CapMilliwatts is int capMw ? capMw / 1000 : null,
            EnforcedGpuPowerLimitWatts = vm.GpuPowerCapState?.EnforcedMilliwatts is int enfMw ? enfMw / 1000 : null,
            IsBiosDiscreteGpuActive = vm.IsBiosDiscreteGpuActive,
            ActiveGpuMuxMode = vm.ActiveGpuMuxMode,
            GpuMuxModeName = vm.GpuMuxModeName,
            AvailableGpuModesSummary = availableModes,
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
            ConfiguredRgbBrightness = authoritativeBri,
            BrightnessSourceLabel = briSourceLabel,
            BacklightTimeoutSeconds = vm.KbdTimeoutSeconds,
            FanControlStateSummary = fanDiag.State.ToString(),
            FanControlDetailsSummary = fanDiag.Backend.ToString(),
            FanControlBackend = fanDiag.Backend.ToString(),
            FanFactoryReferenceSource = fanDiag.FactoryReferenceSource,
            FanCoolingVariant = coolingVariantConcise,
            FanVariantDetectionSource = fanDiag.FactoryReferenceSource,
            FanFactoryMaxCpuRpm = fanDiag.FirmwareMaxCpuRpm,
            FanFactoryMaxGpuRpm = fanDiag.FirmwareMaxGpuRpm,
            FanMeasuredMaxCpuRpm = fanDiag.MeasuredMaxCpuRpm,
            FanMeasuredMaxGpuRpm = fanDiag.MeasuredMaxGpuRpm,
            SupportedFanModes = fanDiag.RpmEditorAvailable ? "Auto, Max, Custom (Curve & Slider)" : "Auto, Max, Custom (Percentage)",
            CoolBoostSupported = fanDiag.CoolBoostSupported,
            CoolBoostEnabled = fanDiag.CoolBoostEnabled,
            LiveFanTableVerified = fanDiag.NativeFanTableSupported || string.Equals(fanDiag.FactoryReferenceSource, "Live EC XRAM", StringComparison.OrdinalIgnoreCase),
            NativeFanTableSupported = false, // Native writable fan table is not yet validated for production.
            CpuTemperatureC = TryParseTempC(vm.CpuTemperatureText),
            GpuTemperatureC = TryParseTempC(vm.GpuTemperatureText),
            SupportedPerformanceModes = vm.SourceProfileNames.Count > 0
                ? vm.SourceProfileNames
                : ProfileManager.BuildProfileNames(vm.SupportedPowerModes),
            RecentDiagnosticMessage = vm.DiagnosticMessage
        };
    }

    private void ApplyReport(HardwareDiagnosticsReport report)
    {
        TextLastCollected.Text = $"Last collected: {report.GeneratedAtUtc.ToLocalTime():HH:mm:ss}";
        UpdateLogSizeText();

        SystemRowsList.ItemsSource = new DiagnosticRowItem[]
        {
            new(LocalizationService.Get("Manufacturer_and_Model"), $"{report.Manufacturer} {report.Model}".Trim()),
            new(LocalizationService.Get("Diag_Label_Motherboard"), report.Motherboard),
            new(LocalizationService.Get("Diag_Label_Sku"), report.Sku),
            new(LocalizationService.Get("BIOS_Version"), report.BiosVersion),
            new(LocalizationService.Get("Diag_Label_EcFirmware"), report.EcFirmwareVersion),
            new("Active Mode / Power Source", $"{report.ActivePerformanceMode} / {report.PowerSource}"),
            new(LocalizationService.Get("Windows_Version"), report.WindowsVersion),
            new(LocalizationService.Get("PreySense_Version"), $"{report.PreySenseVersion} ({report.CommitRevision})"),
            new(LocalizationService.Get("CPU_Model"), report.CpuModel),
            new(LocalizationService.Get("GPU_Models"), string.Join(", ", report.GpuModels)),
            new(LocalizationService.Get("Driver_Status"), report.DriverStatus),
            new(LocalizationService.Get("Supported_Performance_Modes"), string.Join(", ", report.SupportedPerformanceModes))
        };

        if (report.CpuPower is { } cpu)
        {
            CpuPowerRowsList.ItemsSource = new DiagnosticRowItem[]
            {
                new(LocalizationService.Get("Diag_Label_ConfiguredLimits"), $"{FmtW(cpu.ConfiguredPl1Watts)} / {FmtW(cpu.ConfiguredPl2Watts)} / {(cpu.ConfiguredTauSeconds is int t ? $"{t} s" : "—")}"),
                new(LocalizationService.Get("Diag_Label_EcRequestedLimits"), $"{FmtWD(cpu.EcRequestedPl1Watts)} / {FmtWD(cpu.EcRequestedPl2Watts)}"),
                new("MSR PL1 / PL2 (Lock)", $"{FmtW(cpu.MsrPl1Watts)} / {FmtW(cpu.MsrPl2Watts)} ({(cpu.MsrLocked is bool ml ? (ml ? "Locked" : "Unlocked") : "—")})"),
                new("MMIO PL1 / PL2 (Lock)", $"{FmtW(cpu.MmioPl1Watts)} / {FmtW(cpu.MmioPl2Watts)} ({(cpu.MmioLocked is bool mml ? (mml ? "Locked" : "Unlocked") : "—")})"),
                new(LocalizationService.Get("Diag_Label_CpuBoostPolicy"), cpu.CpuBoostPolicy ?? "—"),
                new("Software Adjustment Range", $"{cpu.SoftwarePl1Range ?? "—"} / {cpu.SoftwareTauRange ?? "—"}"),
                new("Factory Mode Limits", cpu.FactoryModeLimitsSummary ?? "—"),
                new(LocalizationService.Get("Diag_Label_PowerInterfaces"), cpu.AvailableInterfaces ?? "—")
            };
        }

        if (report.GpuDisplay is { } gpu)
        {
            GpuDisplayRowsList.ItemsSource = new DiagnosticRowItem[]
            {
                new(LocalizationService.Get("Diag_Label_CurrentGpuMode"), gpu.CurrentGpuMode ?? "—"),
                new(LocalizationService.Get("Diag_Label_AvailableGpuModes"), gpu.AvailableModes ?? "—"),
                new(LocalizationService.Get("Diag_Label_GpuPowerRange"), gpu.GpuPowerRange ?? "—"),
                new(LocalizationService.Get("Diag_Label_GpuPowerLimits"), $"{FmtW(gpu.FactoryGpuPowerLimitWatts)} / {FmtW(gpu.ConfiguredGpuPowerLimitWatts)} / {FmtW(gpu.EnforcedGpuPowerLimitWatts)}"),
                new(LocalizationService.Get("Diag_Label_Vbios"), gpu.VbiosVersion ?? "—"),
                new(LocalizationService.Get("Diag_Label_DdsMux"), $"{gpu.DdsCapability ?? "—"} / {gpu.BiosMuxCapability ?? "—"}"),
                new(LocalizationService.Get("Diag_Label_EcVgaf"), gpu.EcVgafDgpuActive is bool v ? (v ? "Awake (1)" : "Asleep (0)") : "—"),
                new(LocalizationService.Get("Diag_Label_DisplayPanel"), gpu.DisplayPanel ?? "—"),
                new("Current Refresh Rate", gpu.CurrentResolutionAndRefresh ?? "—"),
                new("Internal / External Refresh Rates", $"{gpu.InternalRefreshRates ?? "—"} / {gpu.ExternalRefreshRates ?? "—"}")
            };
        }

        if (report.FansThermal is { } fans)
        {
            FansThermalRowsList.ItemsSource = new DiagnosticRowItem[]
            {
                new(LocalizationService.Get("Diag_Label_FanBackend"), fans.FanControlBackend ?? "—"),
                new(LocalizationService.Get("Diag_Label_ReferenceSource"), fans.FactoryReferenceSource ?? "—"),
                new(LocalizationService.Get("Diag_Label_CoolingVariant"), fans.CoolingVariant ?? "—"),
                new(LocalizationService.Get("Diag_Label_FactoryMaxRpm"), $"{FmtRpm(fans.FactoryMaxCpuRpm)} / {FmtRpm(fans.FactoryMaxGpuRpm)}"),
                new(LocalizationService.Get("Diag_Label_MeasuredMaxRpm"), $"{FmtRpm(fans.MeasuredMaxCpuRpm)} / {FmtRpm(fans.MeasuredMaxGpuRpm)}"),
                new("Current CPU / GPU RPM", $"{FmtRpm(fans.CurrentCpuRpm)} / {FmtRpm(fans.CurrentGpuRpm)}"),
                new(LocalizationService.Get("Diag_Label_ActiveFanStage"), fans.ActiveFanStage is int st ? st.ToString() : "—"),
                new("Live Table Source", fans.LiveTableSourceStatus ?? "—"),
                new("Native Fan Control", fans.NativeFanControlStatus ?? "—"),
                new(LocalizationService.Get("Diag_Label_CoolBoost"), fans.CoolBoostStatus ?? "—"),
                new(LocalizationService.Get("Diag_Label_VerifiedTemps"), fans.VerifiedTemperaturesSummary ?? "—")
            };
        }

        if (report.BatteryAc is { } bat)
        {
            BatteryAcRowsList.ItemsSource = new DiagnosticRowItem[]
            {
                new("Factory Adapter", FmtW(bat.FactoryAdapterWatts)),
                new(LocalizationService.Get("Diag_Label_ConfiguredAdapterLimit"), FmtW(bat.ConfiguredAdapterLimitWatts)),
                new("EC Adapter Power Class (ACTP)", bat.EcActpPowerClassWatts is int aw ? $"{aw} W ({(bat.RawActpCode is byte rc ? $"0x{rc:X2}" : "—")})" : "—"),
                new("Firmware-Calculated Wattage (0x012E)", FmtW(bat.FirmwareCalculatedAdapterWatts)),
                new("Physical Adapter", "Not independently detected"),
                new(LocalizationService.Get("Diag_Label_HybridThrottle"), bat.HybridPowerThrottled is bool ht ? (ht ? "Active" : "Inactive") : "—"),
                new(LocalizationService.Get("Battery_Charge_Limit"), bat.BatteryChargeLimitPercent is int cl ? $"{cl}%" : "—"),
                new(LocalizationService.Get("Diag_Label_BatteryCapacity"), $"{FmtWh(bat.DesignCapacityMwh)} / {FmtWh(bat.FullChargeCapacityMwh)}"),
                new(LocalizationService.Get("Diag_Label_BatteryHealth"), bat.BatteryHealthPercent is double hp ? $"{hp:F1}%" : "—"),
                new(LocalizationService.Get("Diag_Label_BatteryTemp"), bat.BatteryTemperatureC is double bt ? $"{bt:F1} °C" : "—"),
                new(LocalizationService.Get("Diag_Label_BatteryVoltageCurrent"), $"{(bat.BatteryVoltageMv is int bv ? $"{bv / 1000.0:F3} V" : "—")} / {(bat.BatteryCurrentMa is int ba ? $"{ba / 1000.0:F2} A" : "—")}"),
                new(LocalizationService.Get("Diag_Label_CellVoltages"), bat.CellVoltagesMv is { Count: > 0 } cells ? string.Join(", ", cells.Select(c => $"{c / 1000.0:F3} V")) : "—"),
                new("Cell Voltage Difference", bat.CellVoltageDifferenceMv is int diff ? $"{diff} mV" : "—"),
                new(LocalizationService.Get("Diag_Label_CycleCount"), bat.CycleCount is int cc ? cc.ToString() : "—")
            };
        }

        if (report.LightingEc is { } lec)
        {
            var rows = new List<DiagnosticRowItem>
            {
                new(LocalizationService.Get("Diag_Label_EcChip"), lec.EcChipId ?? "—"),
                new(LocalizationService.Get("Diag_Label_EcAccess"), lec.EcAccessMechanism ?? "—"),
                new(LocalizationService.Get("Diag_Label_UmasFlag"), lec.UmasFlag is bool um ? (um ? "1" : "0") : "—"),
                new(LocalizationService.Get("Diag_Label_LightingDevices"), lec.LightingDevices is { Count: > 0 } devs ? string.Join(", ", devs) : "—"),
                new(LocalizationService.Get("Diag_Label_EcBrightness"), lec.EcReportedBrightness is int eb ? $"{eb}%" : "—"),
                new($"{lec.BrightnessSourceLabel ?? "Configured"} Brightness", lec.ConfiguredRgbBrightness is int cb ? $"{cb}%" : "—"),
                new(LocalizationService.Get("Diag_Label_BacklightTimeout"), lec.BacklightTimeoutSeconds is int to ? (to == 0 ? "Always On" : $"{to} s") : "—")
            };
            if (lec.EcBrightnessStep is int step)
                rows.Add(new("EC Brightness Step", $"{step} / 4"));
            if (lec.EcPwmBrightness is int pwm)
                rows.Add(new("EC PWM Brightness", $"{pwm}%"));
            if (lec.EcBacklightActive is bool active)
                rows.Add(new("Backlight Active", active ? "On" : "Off"));
            if (lec.EcTimeoutSeconds is int ecTo)
                rows.Add(new("EC Backlight Timeout", ecTo == 0 ? "Always On" : $"{ecTo} s"));
            if (lec.EcRemainingCountdownSeconds is int cd)
                rows.Add(new("Remaining Countdown", $"{cd} s"));
            rows.Add(new(LocalizationService.Get("Diag_Label_BrightnessSync"), lec.BrightnessSyncStatus ?? "—"));
            LightingEcRowsList.ItemsSource = rows;
        }

        if (report.Failures.Count == 0)
        {
            TextNoFailures.Visibility = report.RuntimeWarnings is { Count: > 0 } ? Visibility.Collapsed : Visibility.Visible;
            FailuresList.Visibility = Visibility.Collapsed;
            FailuresList.ItemsSource = null;
        }
        else
        {
            TextNoFailures.Visibility = Visibility.Collapsed;
            FailuresList.Visibility = Visibility.Visible;
            FailuresList.ItemsSource = report.Failures.Select(f => $"• {f}").ToArray();
            ExpFailures.IsExpanded = true;
        }

        if (report.RuntimeWarnings is { Count: > 0 } warnings)
        {
            RuntimeWarningsList.Visibility = Visibility.Visible;
            RuntimeWarningsList.ItemsSource = warnings.Select(w => $"• {w}").ToArray();
        }
        else
        {
            RuntimeWarningsList.Visibility = Visibility.Collapsed;
            RuntimeWarningsList.ItemsSource = null;
        }
    }

    private void UpdateLogSizeText()
    {
        try
        {
            if (File.Exists(AppLogger.LogPath))
            {
                long bytes = new FileInfo(AppLogger.LogPath).Length;
                TextLogSize.Text = bytes >= 1024 * 1024
                    ? $"preysense.log ({bytes / (1024.0 * 1024.0):F2} MB)"
                    : $"preysense.log ({bytes / 1024.0:F1} KB)";
            }
            else
            {
                TextLogSize.Text = "preysense.log (0 KB)";
            }
        }
        catch
        {
            TextLogSize.Text = string.Empty;
        }
    }

    private static string FmtWh(int? mwh) => mwh is int m ? $"{m / 1000.0:F2} Wh" : "—";

    private static int? TryParseTempC(string? text)
    {
        if (string.IsNullOrWhiteSpace(text)) return null;
        string digits = new(text.TakeWhile(c => char.IsDigit(c) || c == '-').ToArray());
        return int.TryParse(digits, out int val) ? val : null;
    }

    private static string FmtW(int? watts) => watts is int w ? $"{w} W" : "—";
    private static string FmtWD(double? watts) => watts is double w ? $"{w:F1} W" : "—";
    private static string FmtRpm(int? rpm) => rpm is int r ? $"{r:N0} RPM" : "—";
    private static string FmtMwh(int? mwh) => mwh is int m ? $"{m:N0} mWh" : "—";

    private void OpenLogsButton_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            AppLogger.Flush(TimeSpan.FromMilliseconds(500));
            string logPath = AppLogger.LogPath;
            string? dir = Path.GetDirectoryName(logPath);
            if (!string.IsNullOrWhiteSpace(dir))
                Directory.CreateDirectory(dir);
            if (!File.Exists(logPath))
                File.WriteAllText(logPath, string.Empty);

            Process.Start(new ProcessStartInfo
            {
                FileName = logPath,
                UseShellExecute = true
            });
        }
        catch (Exception ex)
        {
            AppLogger.Error("Failed to open log file", ex);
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
