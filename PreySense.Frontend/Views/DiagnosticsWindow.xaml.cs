using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using Microsoft.Win32;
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
    private CancellationTokenSource? _calibrationCts;
    private HardwareDiagnosticsReport? _currentReport;
    private MainViewModel? _subscribedVm;
    private bool _isCollecting;
    private bool _isGeneratingReport;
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
    private sealed record PowerLimitRow(string Label, string Pl1, string Pl2);
    private static string L(string key) => LocalizationService.Get(key);
    private static string Unavailable => L("Diag_Unavailable");
    private static string PairRpm(int? cpu, int? gpu) => $"{FmtRpm(cpu)} / {FmtRpm(gpu)}";
    private static string LockState(bool? value) => value.HasValue ? L(value.Value ? "Diag_Locked" : "Diag_Unlocked") : Unavailable;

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
            _calibrationCts?.Cancel();
            _calibrationCts?.Dispose();
            _calibrationCts = null;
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
            or nameof(MainViewModel.GpuPowerCapState)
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
        BtnGenerateReport.IsEnabled = !_isGeneratingReport && _currentReport is not null;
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
                BtnGenerateReport.IsEnabled = !_isGeneratingReport;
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
        int authoritativeBri = isMode ? cfg.Lighting.ModeBrightness : cfg.Lighting.Keyboard.Brightness;
        string briSourceLabel = isMode ? "Mode Lighting" : "Keyboard Lighting";
        var kbdDev = vm.LightingDevices.FirstOrDefault(d => string.Equals(d.Kind, "Keyboard", StringComparison.OrdinalIgnoreCase));
        if (kbdDev?.HasNamedKeys == true && cfg.Lighting.Devices.TryGetValue(kbdDev.Id, out var devCfg))
        {
            if (PreySense.Rgb.ModeKeyLighting.IsFollowMode(devCfg.Mode))
            {
                authoritativeBri = cfg.Lighting.ModeBrightness;
                briSourceLabel = "Mode Lighting (Per-Key)";
            }
            else
            {
                authoritativeBri = devCfg.Brightness;
                briSourceLabel = "Per-Key Profile";
            }
        }

        string activeModeName = ProfileManager.ModeToProfileName(vm.ActivePowerMode);
        var modeIndex = MainViewModel.GpuModeIndex(vm.ActivePowerMode);
        var savedMode = vm.SavedTuningMode(modeIndex, cfg.Tuning);
        var cpuDefaults = cfg.Tuning.FactoryDefaults.GetValueOrDefault(activeModeName);
        var savedGpuLimit = savedMode.GpuPowerCapWatts ?? savedMode.GpuWatts;
        var fanReference = vm.GetFanReferenceResolution();
        var liveFanTable = vm.GetVerifiedLiveFanTable(vm.ActivePowerMode);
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
            ConfiguredTauSeconds = savedMode.TauSeconds ?? cpuDefaults?.TauSeconds,
            SupportedPl1Range = $"5–{PreySense.Core.Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts} W (Software)",
            SupportedPl2Range = $"5–{PreySense.Core.Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts} W (Software)",
            SupportedTauRange = $"1–{PreySense.Core.Driver.CpuPowerLimitConfiguration.InfiniteTauSliderValue} s (Software)",
            FactoryModeLimits = new[] { "Eco", "Quiet", "Balanced", "Performance", "Turbo" }
                .Select(mode => (Mode: mode, Limits: cfg.Tuning.FactoryDefaults.GetValueOrDefault(mode)))
                .Where(entry => entry.Limits is not null)
                .Select(entry => new FactoryModePowerLimit(entry.Mode, entry.Limits!.CpuPl1Watts, entry.Limits.CpuPl2Watts))
                .ToArray(),
            FactoryModeLimitSource = cfg.Tuning.Erm4GpuProfilesSupported switch
            {
                true => "ERM4",
                false => "MMIO",
                _ => null
            },
            IsAdapterPowerLimitAvailable = vm.IsAdapterPowerLimitAvailable,
            ConfiguredAdapterLimitWatts = cfg.Tuning.AdapterPowerLimitWatts,
            IsModeGpuPowerTuningAvailable = vm.IsModeGpuPowerTuningAvailable,
            GpuPowerCapSummary = gpuCapSummary,
            FactoryGpuPowerLimitWatts = cfg.Tuning.FactoryDefaults.GetValueOrDefault(activeModeName)?.GpuWatts,
            ConfiguredGpuPowerLimitWatts = savedGpuLimit,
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
            UsesEcBacklightBrightness = kbdDev?.HasNamedKeys != true,
            BrightnessSourceLabel = briSourceLabel,
            BacklightTimeoutSeconds = cfg.Lighting.Keyboard.BacklightTimeoutSeconds,
            BacklightTimeoutOwner = vm.BacklightTimeoutOwnerForDiagnostics,
            FanControlStateSummary = fanDiag.State.ToString(),
            FanControlDetailsSummary = fanDiag.ActiveBoostTransport,
            FanControlBackend = $"{fanDiag.Backend} ({fanDiag.ActiveBoostTransport})",
            ConfiguredFanBackend = vm.LoadFanProfile(vm.ActivePowerMode).CustomMethod.ToString(),
            FanFactoryReferenceSource = fanDiag.FactoryReferenceSource,
            FanCoolingVariantBit = fanReference.HasVerifiedReference ? fanReference.VariantBit : null,
            FanCoolingVariantSource = fanReference.VariantSource,
            FanVariantDetectionSource = fanDiag.TableVariant,
            FanFactoryMaxCpuRpm = fanDiag.FirmwareMaxCpuRpm,
            FanFactoryMaxGpuRpm = fanDiag.FirmwareMaxGpuRpm,
            FanMeasuredMaxCpuRpm = fanDiag.MeasuredMaxCpuRpm,
            FanMeasuredMaxGpuRpm = fanDiag.MeasuredMaxGpuRpm,
            SupportedFanModes = fanDiag.RpmEditorAvailable ? "Auto, Max, Custom (Curve & Slider)" : "Auto, Max, Custom (Percentage)",
            CoolBoostSupported = fanDiag.CoolBoostSupported,
            CoolBoostEnabled = fanDiag.CoolBoostEnabled,
            BundledFanTable = fanReference.TryGetTable(vm.ActivePowerMode),
            LiveFanTable = liveFanTable,
            FanAppliedCpuPercent = fanDiag.CpuRequestPercent,
            FanAppliedGpuPercent = fanDiag.GpuRequestPercent,
            NativeFanTableExperimentVerified = fanReference.HasVerifiedReference,
            NativeFanTableSupported = fanDiag.NativeFanTableSupported,
            CpuTemperatureC = TryParseTempC(vm.CpuTemperatureText),
            GpuTemperatureC = TryParseTempC(vm.GpuTemperatureText),
            SupportedPerformanceModes = vm.SourceProfileNames.Count > 0
                ? vm.SourceProfileNames
                : ProfileManager.BuildProfileNames(vm.SupportedPowerModes),
            RecentDiagnosticMessage = vm.DiagnosticMessage
        };
    }

    internal void ApplyReport(HardwareDiagnosticsReport report)
    {
        _currentReport = report;
        TextLastCollected.Text = LocalizationService.Format("Diag_LastCollected", report.GeneratedAtUtc.ToLocalTime());
        TextFailureCount.Text = LocalizationService.Format("Diag_FailureCount", report.Failures.Count);
        UpdateLogSizeText();

        var systemRows = new List<DiagnosticRowItem>
        {
            new(LocalizationService.Get("Manufacturer_and_Model"), $"{report.Manufacturer} {report.Model}".Trim()),
            new(LocalizationService.Get("Diag_Label_Motherboard"), report.Motherboard)
        };
        if (!string.IsNullOrWhiteSpace(report.Sku) && !string.Equals(report.Sku, "Not specified", StringComparison.OrdinalIgnoreCase))
            systemRows.Add(new(LocalizationService.Get("Diag_Label_Sku"), report.Sku));
        systemRows.AddRange(new DiagnosticRowItem[]
        {
            new(LocalizationService.Get("BIOS_Version"), report.BiosVersion),
            new(LocalizationService.Get("Diag_Label_EcFirmware"), report.EcFirmwareVersion),
            new(L("Diag_Label_EcProfile"), report.EcCompatibilityProfile ?? Unavailable),
            new(L("Diag_Label_TelemetryBackend"), report.TelemetryBackend ?? Unavailable),
            new(L("Diag_ModeAndPower"), $"{report.ActivePerformanceMode} / {report.PowerSource}"),
            new(LocalizationService.Get("Windows_Version"), report.WindowsVersion),
            new(LocalizationService.Get("PreySense_Version"), $"{report.PreySenseVersion} ({report.CommitRevision})"),
            new(LocalizationService.Get("CPU_Model"), report.CpuModel),
            new(LocalizationService.Get("GPU_Models"), string.Join(", ", report.GpuModels)),
            new(LocalizationService.Get("Driver_Status"), report.DriverStatus),
            new(LocalizationService.Get("Supported_Performance_Modes"), string.Join(", ", report.SupportedPerformanceModes))
        });
        SystemRowsList.ItemsSource = systemRows;

        if (report.CpuPower is { } cpu)
        {
            CpuLimitsTable.ItemsSource = new PowerLimitRow[]
            {
                new(L("Diag_Configured"), FmtW(cpu.ConfiguredPl1Watts), FmtW(cpu.ConfiguredPl2Watts)),
                new(L("Diag_EcRequested"), FmtWD(cpu.EcRequestedPl1Watts), FmtWD(cpu.EcRequestedPl2Watts)),
                new("MSR", FmtW(cpu.MsrPl1Watts), FmtW(cpu.MsrPl2Watts)),
                new("MMIO", FmtW(cpu.MmioPl1Watts), FmtW(cpu.MmioPl2Watts))
            };
            CpuPowerRowsList.ItemsSource = new DiagnosticRowItem[]
            {
                new(L("Diag_MsrMmioLocks"), $"{LockState(cpu.MsrLocked)} / {LockState(cpu.MmioLocked)}"),
                new(L("Diag_Label_CpuBoostPolicy"), LocalStatus(cpu.CpuBoostPolicy)),
                new(L("Diag_ConfiguredTau"), cpu.ConfiguredTauSeconds is int t ? (t == 0 ? L("Off") : PreySense.Core.Driver.CpuPowerLimitConfiguration.FormatTauSelection(t)) : Unavailable)
            };
            FactoryLimitsTable.ItemsSource = cpu.FactoryModeLimits?.Select(mode =>
                new PowerLimitRow(L(mode.Mode), FmtW(mode.Pl1Watts), FmtW(mode.Pl2Watts))).ToArray();
            FactoryLimitsNote.Text = cpu.FactoryModeLimits is { Count: > 0 }
                ? LocalizationService.Format("Diag_FactoryConditions", cpu.FactoryModeLimitSource ?? L("Diag_Unknown"))
                : L("Diag_FactoryNotCaptured");
        }

        if (report.GpuDisplay is { } gpu)
        {
            var gpuRows = new List<DiagnosticRowItem>
            {
                new(LocalizationService.Get("Diag_Label_CurrentGpuMode"), gpu.CurrentGpuMode ?? Unavailable),
                new(LocalizationService.Get("Diag_Label_AvailableGpuModes"), gpu.AvailableModes ?? Unavailable),
                new(LocalizationService.Get("Diag_Label_GpuPowerRange"), gpu.GpuPowerRange ?? LocalStatus(gpu.GpuPowerRangeStatus))
            };
            gpuRows.Add(new(L("Diag_GpuFactory"), FmtW(gpu.FactoryGpuPowerLimitWatts)));
            gpuRows.Add(new(L("Diag_GpuConfigured"), FmtW(gpu.ConfiguredGpuPowerLimitWatts)));
            gpuRows.Add(new(L("Diag_GpuEnforced"), FmtW(gpu.EnforcedGpuPowerLimitWatts)));
            gpuRows.Add(new(L("Diag_GpuVbiosDefault"), FmtW(gpu.VbiosDefaultPowerLimitWatts)));
            if (!string.IsNullOrWhiteSpace(gpu.VbiosVersion))
                gpuRows.Add(new(LocalizationService.Get("Diag_Label_Vbios"), LocalStatus(gpu.VbiosVersion)));
            gpuRows.Add(new(LocalizationService.Get("Diag_Label_DdsMux"), $"{LocalStatus(gpu.DdsCapability)} / {LocalStatus(gpu.BiosMuxCapability)}"));
            if (gpu.EcVgafDgpuActive is bool vgaf)
                gpuRows.Add(new("dGPU Power State", vgaf ? L("Diag_GpuAwake") : L("Diag_GpuAsleep")));
            if (!string.IsNullOrWhiteSpace(gpu.DisplayPanel))
                gpuRows.Add(new(LocalizationService.Get("Diag_Label_DisplayPanel"), gpu.DisplayPanel));
            gpuRows.Add(new(L("Diag_CurrentRefresh"), gpu.CurrentResolutionAndRefresh ?? Unavailable));
            if (!string.IsNullOrWhiteSpace(gpu.InternalRefreshRates) || !string.IsNullOrWhiteSpace(gpu.ExternalRefreshRates))
                gpuRows.Add(new(L("Diag_DisplayRefresh"), $"{gpu.InternalRefreshRates ?? Unavailable} / {gpu.ExternalRefreshRates ?? Unavailable}"));
            GpuDisplayRowsList.ItemsSource = gpuRows;
        }

        if (report.FansThermal is { } fans)
        {
            var fanRows = new List<DiagnosticRowItem>
            {
                new(LocalizationService.Get("Diag_Label_FanBackend"),
                    !string.IsNullOrWhiteSpace(fans.ConfiguredFanBackend) && !string.Equals(fans.ConfiguredFanBackend, fans.FanControlBackend, StringComparison.Ordinal)
                        ? $"{LocalStatus(fans.ConfiguredFanBackend)} -> {LocalStatus(fans.FanControlBackend)}"
                        : LocalStatus(fans.FanControlBackend)),
                new(LocalizationService.Get("Diag_Label_CoolingVariant"), FormatCoolingVariant(fans)),
                new(LocalizationService.Get("Diag_Label_FactoryMaxRpm"), $"{FmtRpm(fans.FactoryMaxCpuRpm)} / {FmtRpm(fans.FactoryMaxGpuRpm)}")
            };
            fanRows.Add(new(L("Diag_Label_ReferenceSource"),
                fans.FactoryMaxCpuRpm.HasValue ? L("Diag_BundledFirmware") : Unavailable));
            fanRows.Add(new(L("Diag_Label_LiveFanTable"), LocalStatus(fans.LiveTableSourceStatus)));
            fanRows.Add(new(L("Diag_Label_MeasuredMaxRpm"), fans.MeasuredMaxCpuRpm is null && fans.MeasuredMaxGpuRpm is null
                ? L("Diag_NotCalibrated") : PairRpm(fans.MeasuredMaxCpuRpm, fans.MeasuredMaxGpuRpm)));
            fanRows.Add(new(L("Diag_CurrentRpm"), PairRpm(fans.CurrentCpuRpm, fans.CurrentGpuRpm)));
            fanRows.Add(new(L("Diag_FactoryTargetRpm"), PairRpm(fans.StageTargetCpuRpm, fans.StageTargetGpuRpm)));
            fanRows.Add(new(L("Diag_RequestedRpm"), PairRpm(fans.RequestedCpuRpm, fans.RequestedGpuRpm)));
            if (fans.ActiveFanStage is int st)
                fanRows.Add(new(LocalizationService.Get("Diag_Label_ActiveFanStage"), st.ToString()));
            fanRows.Add(new(L("Diag_NativeFanControl"), LocalStatus(fans.NativeFanControlStatus)));
            if (!string.IsNullOrWhiteSpace(fans.CoolBoostStatus))
                fanRows.Add(new(LocalizationService.Get("Diag_Label_CoolBoost"), fans.CoolBoostStatus));
            if (!string.IsNullOrWhiteSpace(fans.VerifiedTemperaturesSummary))
                fanRows.Add(new(LocalizationService.Get("Diag_Label_VerifiedTemps"), fans.VerifiedTemperaturesSummary));
            FansThermalRowsList.ItemsSource = fanRows;

            bool liveVerified = string.Equals(fans.LiveTableSourceStatus, "Live EC XRAM", StringComparison.Ordinal);
            bool hasDiscrepancy =
                (fans.MeasuredMaxCpuRpm is int mc && fans.FactoryMaxCpuRpm is int fc && Math.Abs(mc - fc) > FanReferenceResolver.VariantInferenceToleranceRpm)
                || (fans.MeasuredMaxGpuRpm is int mg && fans.FactoryMaxGpuRpm is int fg && Math.Abs(mg - fg) > FanReferenceResolver.VariantInferenceToleranceRpm);
            bool showCalibration = !fans.FactoryMaxCpuRpm.HasValue || !liveVerified || hasDiscrepancy;
            FansCalibrationPanel.Visibility = showCalibration && DataContext is MainViewModel ? Visibility.Visible : Visibility.Collapsed;
        }

        if (report.BatteryAc is { } bat)
        {
            var batRows = new List<DiagnosticRowItem>();
            if (!string.IsNullOrWhiteSpace(bat.ActivePowerInlet))
                batRows.Add(new(L("Diag_Label_ActivePowerSource"), bat.ActivePowerInlet));
            if (!string.IsNullOrWhiteSpace(bat.UsbCContractSummary))
                batRows.Add(new(L("Diag_Label_UsbCNegotiatedContract"), bat.UsbCContractSummary));
            batRows.Add(new(L("Diag_FactoryAdapter"), FmtW(bat.FactoryAdapterWatts)));
            batRows.Add(new(LocalizationService.Get("Diag_Label_ConfiguredAdapterLimit"), FmtW(bat.ConfiguredAdapterLimitWatts)));
            batRows.Add(new(L("Diag_EcAdapterClass"), FmtW(bat.EcActpPowerClassWatts)));
            batRows.Add(new(L("Diag_EcAdapterWatts"), FmtW(bat.FirmwareCalculatedAdapterWatts)));
            batRows.Add(new(L("Diag_ChargerInputCurrentRegister"), bat.ChargerInputCurrentRegister is int ic
                ? LocalizationService.Format("Diag_FirmwareTableUnits", ic)
                : Unavailable));
            if (bat.EcRequestedPl1Watts is double ecPl1 || bat.EcRequestedPl2Watts is double ecPl2)
                batRows.Add(new(L("Diag_Label_EcRequestedPowerLimits"), $"{(bat.EcRequestedPl1Watts is double p1 ? $"{p1:0.#} W" : Unavailable)} / {(bat.EcRequestedPl2Watts is double p2 ? $"{p2:0.#} W" : Unavailable)}"));
            batRows.Add(new(L("Diag_PhysicalAdapter"), L("Diag_Unknown")));
            if (bat.HybridPowerThrottled is bool ht)
                batRows.Add(new(LocalizationService.Get("Diag_Label_HybridThrottle"), ht ? "Active" : "Inactive"));
            batRows.Add(new(LocalizationService.Get("Battery_Charge_Limit"), bat.BatteryChargeLimitPercent is int cl ? $"{cl}%" : Unavailable));
            batRows.Add(new(LocalizationService.Get("Diag_Label_BatteryCapacity"), $"{FmtWh(bat.DesignCapacityMwh)} / {FmtWh(bat.FullChargeCapacityMwh)}"));
            if (bat.BatteryHealthPercent is double hp)
                batRows.Add(new(LocalizationService.Get("Diag_Label_BatteryHealth"), $"{hp:F1}%"));
            if (bat.BatteryTemperatureC is double bt)
                batRows.Add(new(LocalizationService.Get("Diag_Label_BatteryTemp"), $"{bt:F1} °C"));
            batRows.Add(new(LocalizationService.Get("Diag_Label_BatteryVoltageCurrent"),
                $"{(bat.BatteryVoltageMv is int bv ? $"{bv / 1000.0:F3} V" : Unavailable)} / {(bat.BatteryCurrentMa is int ba ? $"{ba / 1000.0:F2} A" : Unavailable)}"));
            if (bat.CellVoltageDifferenceMv is int diff)
                batRows.Add(new(L("Diag_CellVoltageDelta"), $"{diff} mV"));
            if (bat.CycleCount is int cc)
                batRows.Add(new(LocalizationService.Get("Diag_Label_CycleCount"), cc.ToString()));
            BatteryAcRowsList.ItemsSource = batRows;
        }

        if (report.LightingEc is { } lec)
        {
            var rows = new List<DiagnosticRowItem>
            {
                new(LocalizationService.Get("Diag_Label_EcChip"), lec.EcChipId ?? Unavailable),
                new(LocalizationService.Get("Diag_Label_LightingDevices"), lec.LightingDevices is { Count: > 0 } devs ? string.Join(", ", devs) : Unavailable),
                new(L("Diag_Label_ConfiguredBrightness"), lec.ConfiguredRgbBrightness is int cb ? $"{cb}%" : Unavailable),
                new(LocalizationService.Get("Diag_Label_EcBrightness"), lec.EcReportedBrightness is int eb ? $"{eb}%" : Unavailable)
            };
            if (lec.EcPwmBrightness is int pwm)
                rows.Add(new(L("Diag_EcPwm"), $"{pwm}%"));
            rows.Add(new(L("Diag_Label_TimeoutOwner"), LocalStatus(lec.BacklightTimeoutOwner)));
            rows.Add(new(LocalizationService.Get("Diag_Label_BacklightTimeout"), lec.BacklightTimeoutSeconds is int to ? (to == 0 ? L("Diag_AlwaysOn") : $"{to} s") : Unavailable));
            rows.Add(new(L("Diag_EcTimeout"), lec.EcTimeoutSeconds is int ecTo
                ? (ecTo == 0 ? L("Diag_AlwaysOn") : $"{ecTo} s") : Unavailable));
            if (lec.EcBacklightActive is bool active)
                rows.Add(new(L("Diag_ActiveBacklight"), active ? L("Diag_On") : L("Off")));
            rows.Add(new(LocalizationService.Get("Diag_Label_BrightnessSync"), LocalStatus(lec.BrightnessSyncStatus)));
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

    private static string FormatCoolingVariant(FansThermalDiagnosticsSection fans)
    {
        if (fans.CoolingVariantBit is not int variant)
            return fans.CoolingVariant ?? Unavailable;

        string key = fans.CoolingVariantSource switch
        {
            FanVariantSource.DirectEcXramSelector => "Diag_VariantDetected",
            FanVariantSource.InferredFromMeasuredMaxRpm => "Diag_VariantInferred",
            _ => "Diag_VariantAssumed"
        };
        return LocalizationService.Format(key, variant);
    }

    private static string LocalStatus(string? value) => value switch
    {
        null or "" or "Unavailable" => Unavailable,
        "Unknown" or "dGPU power state unknown" => L("Diag_Unknown"),
        "Unsupported" => L("Diag_Unsupported"),
        "Supported" => L("Diag_Supported"),
        "dGPU asleep" => L("Diag_GpuAsleep"),
        "Live EC XRAM" => L("Diag_LiveEc"),
        "Experimental - not enabled" => L("Diag_Experimental"),
        "PercentageBoost" => L("Diag_PercentageBoost"),
        "FactoryReferenceHeadroom" => L("Diag_FactoryHeadroom"),
        "NativeFanTable" => L("Diag_LiveEc"),
        "Separate RGB transport" => L("Diag_SeparateRgb"),
        "Synchronized" => L("Diag_Synchronized"),
        "Software" => L("Diag_Software"),
        "Firmware" => L("Diag_Firmware"),
        "Always On" => L("Diag_AlwaysOn"),
        _ when value.StartsWith("Mismatch", StringComparison.Ordinal) => L("Diag_Mismatch"),
        _ => value
    };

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

    private static string FmtWh(int? mwh) => mwh is int m ? $"{m / 1000.0:F2} Wh" : Unavailable;

    private static int? TryParseTempC(string? text)
    {
        if (string.IsNullOrWhiteSpace(text)) return null;
        string digits = new(text.TakeWhile(c => char.IsDigit(c) || c == '-').ToArray());
        return int.TryParse(digits, out int val) ? val : null;
    }

    private static string FmtW(int? watts) => watts is int w ? $"{w} W" : Unavailable;
    private static string FmtWD(double? watts) => watts is double w ? $"{w:0.#} W" : Unavailable;
    private static string FmtRpm(int? rpm) => rpm is int r ? $"{r:N0} RPM" : Unavailable;
    private static string FmtMwh(int? mwh) => mwh is int m ? $"{m:N0} mWh" : Unavailable;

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

    private async void GenerateReportButton_Click(object sender, RoutedEventArgs e)
    {
        if (_isGeneratingReport || (_isCollecting && _currentReport is null))
            return;

        _isGeneratingReport = true;
        BtnGenerateReport.IsEnabled = false;
        TextGenerateReport.Text = L("Generating_Report");
        try
        {
            // Export the same timestamped snapshot the user sees. Refresh is the explicit resampling action.
            if (_currentReport is null)
                await RefreshDiagnosticsAsync();
            if (_currentReport is not { } report || !IsLoaded)
                return;

            var dialog = new SaveFileDialog
            {
                Title = L("Generate_Report"),
                DefaultExt = ".md",
                Filter = "Markdown Report (*.md)|*.md|All Files (*.*)|*.*",
                FileName = $"PreySense-HardwareReport-{report.GeneratedAtUtc.ToLocalTime():yyyy-MM-dd-HHmmss}.md",
                AddExtension = true
            };

            if (dialog.ShowDialog(this) != true || string.IsNullOrWhiteSpace(dialog.FileName))
                return;

            string markdown = HardwareDiagnosticsService.FormatMarkdownReport(report);
            await File.WriteAllTextAsync(dialog.FileName, markdown, Encoding.UTF8);

            var resultDialog = new CustomModalDialog
            {
                Owner = this,
                HeaderSubtitle = L("Report_Generated_Title"),
                Message = LocalizationService.Format("Report_Generated_Message", Path.GetFileName(dialog.FileName)),
                ConfirmText = L("Open_Report"),
                CancelText = L("OK"),
                ShowCancelButton = true
            };
            if (resultDialog.ShowDialog() == true)
            {
                Process.Start(new ProcessStartInfo
                {
                    FileName = dialog.FileName,
                    UseShellExecute = true
                });
            }
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Failed to generate diagnostics report: {ex.Message}");
        }
        finally
        {
            _isGeneratingReport = false;
            if (IsLoaded)
            {
                BtnGenerateReport.IsEnabled = true;
                TextGenerateReport.Text = L("Generate_Report");
            }
        }
    }

    private async void MeasureFanRpmButton_Click(object sender, RoutedEventArgs e)
    {
        if (DataContext is not MainViewModel vm)
            return;

        if (_calibrationCts is { } existing)
        {
            existing.Cancel();
            return;
        }

        _calibrationCts = new CancellationTokenSource();
        BtnMeasureFanRpm.Content = L("Cancel");
        try
        {
            await vm.MeasureFanMaxRpmAsync(_calibrationCts.Token);
            if (IsLoaded)
                await RefreshDiagnosticsAsync();
        }
        finally
        {
            _calibrationCts?.Dispose();
            _calibrationCts = null;
            if (IsLoaded)
                BtnMeasureFanRpm.Content = L("Measure_Fan_RPM");
        }
    }
}
