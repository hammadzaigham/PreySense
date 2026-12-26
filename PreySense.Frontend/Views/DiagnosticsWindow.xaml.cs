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
using PreySense.Core.Hardware;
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

    private sealed record DiagnosticRowItem(string Label, string Value, bool AlignRight = false);
    private sealed record PowerLimitRow(string Label, string Pl1, string Pl2, Geometry? Icon = null,
        bool IsActive = false, bool IsConfigured = false, string? Pl1Reference = null, string? Pl2Reference = null)
    {
        public bool HasModeIcon => Icon is not null;
        public bool Pl1Differs => Pl1Reference is not null;
        public bool Pl2Differs => Pl2Reference is not null;
    }
    private static string L(string key) => LocalizationService.Get(key);
    private static string Unavailable => L("Diag_Unavailable");
    private static string PairRpm(int? cpu, int? gpu) => $"CPU {FmtRpm(cpu)} / GPU {FmtRpm(gpu)}";
    private static string LockState(bool? value) => value.HasValue ? L(value.Value ? "Diag_Locked" : "Diag_Unlocked") : Unavailable;

    public DiagnosticsWindow()
    {
        InitializeComponent();
        MaxHeight = Math.Max(420, SystemParameters.WorkArea.Height - 48);
        SyncDebugLoggingFromConfig();
        LocalizationService.Instance.LanguageChanged += OnLanguageChanged;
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
            LocalizationService.Instance.LanguageChanged -= OnLanguageChanged;
            UnsubscribeVm();
            _loadCts?.Cancel();
            _loadCts?.Dispose();
            _loadCts = null;
            DataContext = null;
        };
    }

    private void OnLanguageChanged(object? sender, EventArgs e)
    {
        if (!Dispatcher.CheckAccess())
            return;

        if (_currentReport is { } report)
            RenderReport(report, expandFailures: false);
        SetCollectionStatus(_isCollecting, _currentReport?.GeneratedAtUtc);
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
            IsDebugLoggingEnabled = ConfigurationService.Instance.GetGeneralSettings().DebugLogging;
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
        SetCollectionStatus(isCollecting: true);

        _loadCts?.Cancel();
        _loadCts?.Dispose();
        _loadCts = new CancellationTokenSource();
        CancellationToken ct = _loadCts.Token;

        try
        {
            if (DataContext is MainViewModel vm)
            {
                await vm.EnsureFanCapabilitiesProbedAsync();
                await vm.EnsureAdapterPowerLimitProbedAsync();
            }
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
                SetCollectionStatus(isCollecting: false, _currentReport?.GeneratedAtUtc);
                BtnGenerateReport.IsEnabled = !_isGeneratingReport;
                if (_refreshPending)
                {
                    _refreshPending = false;
                    _ = RefreshDiagnosticsAsync();
                }
            }
        }
    }

    internal void SetCollectionStatus(bool isCollecting, DateTimeOffset? lastCollectedUtc = null)
    {
        BtnRefresh.IsEnabled = !isCollecting;
        if (isCollecting)
        {
            TextLastCollected.Text = LocalizationService.Get("Collecting_Diagnostics");
        }
        else if (lastCollectedUtc is { } timestamp)
        {
            TextLastCollected.Text = LocalizationService.Format("Diag_LastCollected", timestamp.ToLocalTime());
        }
        else
        {
            TextLastCollected.Text = string.Empty;
        }
    }

    private async void RefreshButton_Click(object sender, RoutedEventArgs e)
    {
        if (_isCollecting)
            return;
        await RefreshDiagnosticsAsync();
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
        var modeStates = new (string Name, PreySense.Gpu.GpuModeState State)[]
        {
            ("Auto", vm.GpuCapabilities.Auto),
            ("Optimus", vm.GpuCapabilities.Optimus),
            ("dGPU", vm.GpuCapabilities.AdvancedOptimus),
            ("iGPU Only", vm.GpuCapabilities.IgpuOnly),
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
            IsAdapterPowerLimitAvailable = vm.AdapterPowerLimitCapabilityState,
            ConfiguredAdapterLimitWatts = cfg.Tuning.AdapterPowerLimitWatts,
            IsModeGpuPowerTuningAvailable = vm.IsModeGpuPowerTuningAvailable,
            GpuPowerCapSummary = gpuCapSummary,
            GpuPowerCapUnavailableReason = vm.GpuPowerCapUnavailableReason,
            FactoryGpuPowerLimitWatts = cfg.Tuning.FactoryDefaults.GetValueOrDefault(activeModeName)?.GpuWatts,
            ConfiguredGpuPowerLimitWatts = savedGpuLimit,
            EnforcedGpuPowerLimitWatts = vm.GpuPowerCapState?.EnforcedMilliwatts is int enfMw ? enfMw / 1000 : null,
            IsBiosDiscreteGpuActive = vm.IsBiosDiscreteGpuActive,
            ActiveGpuMuxMode = vm.ActiveGpuMuxMode,
            GpuMuxModeName = vm.GpuMuxModeName,
            AvailableGpuModesSummary = availableModes,
            NvidiaDisplayDisabled = vm.NvidiaDisplayDisabled,
            IsDdsAvailable = vm.IsDdsHardwareSupported,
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
            BundledFanTable = vm.TryGetFactoryFanTable(vm.ActivePowerMode),
            LiveFanTable = liveFanTable,
            FanAppliedCpuPercent = fanDiag.CpuRequestPercent,
            FanAppliedGpuPercent = fanDiag.GpuRequestPercent,
            NativeFanTableActive = fanDiag.Backend == FanControlBackend.NativeFanTable,
            NativeFanTableSupported = fanDiag.NativeFanTableSupported,
            CpuTemperatureC = vm.CpuTemperatureC,
            GpuTemperatureC = vm.GpuTemperatureC,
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
        UpdateLogSizeText();
        RenderReport(report, expandFailures: true);
    }

    private void RenderReport(HardwareDiagnosticsReport report, bool expandFailures)
    {
        TextFailureCount.Text = LocalizationService.Format("Diag_FailureCount", report.Failures.Count);

        var systemRows = new List<DiagnosticRowItem>
        {
            new(LocalizationService.Get("Manufacturer_and_Model"), $"{report.Manufacturer} {report.Model}".Trim()),
            new(LocalizationService.Get("Diag_Label_Motherboard"), report.Motherboard)
        };
        systemRows.AddRange(new DiagnosticRowItem[]
        {
            new(LocalizationService.Get("BIOS_Version"), report.BiosVersion),
            new(LocalizationService.Get("Diag_Label_EcFirmware"), report.EcFirmwareVersion),
            new(L("Diag_ModeAndPower"), $"{L(report.ActivePerformanceMode)} / {L(report.PowerSource)}"),
            new(LocalizationService.Get("Windows_Version"), report.WindowsVersion),
            new(LocalizationService.Get("PreySense_Version"), $"{report.PreySenseVersion} ({report.CommitRevision})"),
            new(LocalizationService.Get("CPU_Model"), report.CpuModel),
            new(LocalizationService.Get("GPU_Models"), string.Join(", ", report.GpuModels)),
            new(LocalizationService.Get("Driver_Status"), report.DriverStatus),
            new(LocalizationService.Get("Supported_Performance_Modes"), string.Join(", ", report.SupportedPerformanceModes.Select(L)))
        });
        if (HasValue(report.TelemetryBackend))
            systemRows.Add(new(L("Diag_Label_TelemetryBackend"),
                System.Text.RegularExpressions.Regex.Replace(report.TelemetryBackend!, @" \(0x[0-9A-Fa-f]+\)", "")));
        SystemRowsList.ItemsSource = systemRows.Where(row => HasValue(row.Value)).ToArray();

        if (report.CpuPower is { } cpu)
        {
            string configuredPl1 = FmtWD(cpu.ConfiguredPl1Watts);
            string configuredPl2 = FmtWD(cpu.ConfiguredPl2Watts);
            CpuLimitsTable.ItemsSource = new PowerLimitRow[]
            {
                new(L("Diag_Configured"), configuredPl1, configuredPl2, IsConfigured: true),
                ReportedEcRequestedLimitRow(L("Diag_EcRequested"), cpu, configuredPl1, configuredPl2),
                ReportedLimitRow("MSR", cpu.MsrPl1Watts, cpu.MsrPl2Watts, configuredPl1, configuredPl2),
                ReportedLimitRow("MMIO", cpu.MmioPl1Watts, cpu.MmioPl2Watts, configuredPl1, configuredPl2)
            };
            var cpuRows = new List<DiagnosticRowItem>();
            if (HasValue(cpu.CpuBoostPolicy))
                cpuRows.Add(new(L("Diag_Label_CpuBoostPolicy"), LocalStatus(cpu.CpuBoostPolicy)));
            if (cpu.ConfiguredTauSeconds is int tau)
                cpuRows.Add(new(L("Diag_ConfiguredTau"), tau == 0 ? L("Off") : PreySense.Core.Driver.CpuPowerLimitConfiguration.FormatTauSelection(tau)));
            if (cpu.MsrLocked.HasValue || cpu.MmioLocked.HasValue)
                cpuRows.Add(new(L("Diag_MsrMmioLocks"), $"{LockState(cpu.MsrLocked)} / {LockState(cpu.MmioLocked)}", AlignRight: true));
            CpuPowerRowsList.ItemsSource = cpuRows;
            FactoryLimitsTable.ItemsSource = cpu.FactoryModeLimits?.Select(mode =>
                new PowerLimitRow(L(mode.Mode), FmtWD(mode.Pl1Watts), FmtWD(mode.Pl2Watts),
                    FactoryModeIcon(mode.Mode), string.Equals(mode.Mode, report.ActivePerformanceMode, StringComparison.OrdinalIgnoreCase))).ToArray();
            FactoryLimitsNote.Text = L("Diag_FactoryNotCaptured");
            FactoryLimitsNote.Visibility = cpu.FactoryModeLimits is { Count: > 0 }
                ? Visibility.Collapsed : Visibility.Visible;
        }

        if (report.GpuDisplay is { } gpu)
        {
            var gpuRows = new List<DiagnosticRowItem>();
            if (HasValue(gpu.CurrentGpuMode)) gpuRows.Add(new(L("Diag_Label_CurrentGpuMode"), LocalGpuMode(gpu.CurrentGpuMode!)));
            if (HasValue(gpu.AvailableModes))
                gpuRows.Add(new(L("Diag_Label_AvailableGpuModes"), string.Join(", ",
                    gpu.AvailableModes!.Split(',', StringSplitOptions.TrimEntries).Select(LocalGpuMode))));
            if (HasValue(gpu.GpuPowerRange ?? gpu.GpuPowerRangeStatus))
                gpuRows.Add(new(L("Diag_Label_GpuPowerRange"), gpu.GpuPowerRange ?? LocalStatus(gpu.GpuPowerRangeStatus)));
            AddWatts(gpuRows, "Diag_GpuConfigured", gpu.ConfiguredGpuPowerLimitWatts);
            AddWatts(gpuRows, "Diag_GpuVbiosDefault", gpu.VbiosDefaultPowerLimitWatts);
            if (HasValue(gpu.VbiosVersion))
                gpuRows.Add(new(LocalizationService.Get("Diag_Label_Vbios"), LocalStatus(gpu.VbiosVersion)));
            if (HasValue(gpu.DdsCapability) || HasValue(gpu.BiosMuxCapability))
                gpuRows.Add(new(L("Diag_Label_DdsMux"), $"{LocalStatus(gpu.DdsCapability)} / {LocalStatus(gpu.BiosMuxCapability)}"));
            if (gpu.EcVgafDgpuActive is bool vgaf)
                gpuRows.Add(new(L("Diag_Label_DgpuPowerState"), vgaf ? L("Diag_GpuAwake") : L("Diag_GpuAsleep")));
            if (!string.IsNullOrWhiteSpace(gpu.DisplayPanel))
                gpuRows.Add(new(LocalizationService.Get("Diag_Label_DisplayPanel"), gpu.DisplayPanel));
            if (!string.IsNullOrWhiteSpace(gpu.CurrentRefreshRate))
                gpuRows.Add(new(L("Diag_CurrentRefresh"), gpu.CurrentRefreshRate));
            if (!string.IsNullOrWhiteSpace(gpu.SupportedRefreshRates))
                gpuRows.Add(new(L("Diag_DisplayRefresh"), gpu.SupportedRefreshRates));
            GpuDisplayRowsList.ItemsSource = gpuRows;
        }

        if (report.FansThermal is { } fans)
        {
            var fanRows = new List<DiagnosticRowItem>();
            if (HasValue(fans.FanControlBackend))
                fanRows.Add(new(L("Diag_Label_FanBackend"), FormatFanBackend(fans.FanControlBackend!)));
            if (fans.CoolingVariantBit.HasValue || HasValue(fans.CoolingVariant))
                fanRows.Add(new(L("Diag_Label_CoolingVariant"), FormatCoolingVariant(fans)));
            AddRpm(fanRows, "Diag_Label_FactoryMaxRpm", fans.FactoryMaxCpuRpm ?? fans.MeasuredMaxCpuRpm,
                fans.FactoryMaxGpuRpm ?? fans.MeasuredMaxGpuRpm);
            AddRpm(fanRows, "Diag_CurrentRpm", fans.CurrentCpuRpm, fans.CurrentGpuRpm);
            if (HasValue(fans.NativeFanControlStatus))
                fanRows.Add(new(L("Diag_NativeFanControl"), LocalStatus(fans.NativeFanControlStatus)));
            if (!string.IsNullOrWhiteSpace(fans.CoolBoostStatus))
                fanRows.Add(new(L("Diag_Label_CoolBoost"), LocalStatus(fans.CoolBoostStatus)));
            string verifiedTemperatures = FormatVerifiedTemperatures(fans, TemperatureDisplay.Current);
            if (verifiedTemperatures.Length > 0)
                fanRows.Add(new(LocalizationService.Get("Diag_Label_VerifiedTemps"), verifiedTemperatures));
            FansThermalRowsList.ItemsSource = fanRows;

        }

        if (report.BatteryAc is { } bat)
        {
            var batRows = new List<DiagnosticRowItem>();
            if (!string.IsNullOrWhiteSpace(bat.ActivePowerInlet))
                batRows.Add(new(L("Diag_Label_ActivePowerSource"), bat.ActivePowerInlet));
            if (!string.IsNullOrWhiteSpace(bat.UsbCContractSummary))
                batRows.Add(new(L("Diag_Label_UsbCNegotiatedContract"), bat.UsbCContractSummary));
            AddWatts(batRows, "Diag_FactoryAdapter", bat.FactoryAdapterWatts);
            AddWatts(batRows, "Diag_Label_ConfiguredAdapterLimit", bat.ConfiguredAdapterLimitWatts);
            if (bat.EcActpPowerClassWatts is int actpWatts)
                batRows.Add(new(L("Diag_Label_ActpClass"), bat.RawActpCode is byte code ? $"{actpWatts} W (0x{code:X2})" : $"{actpWatts} W"));
            else if (bat.RawActpCode is byte rawActp)
                batRows.Add(new(L("Diag_Label_ActpClass"), $"0x{rawActp:X2}"));
            if (bat.ChargerInputCurrentRegister is int inputCurrent)
                batRows.Add(new(L("Diag_Label_ChargerInputCurrent"), inputCurrent.ToString()));
            if (bat.BatteryChargeLimitPercent is int cl)
                batRows.Add(new(L("Battery_Charge_Limit"), $"{cl}%"));
            if (bat.DesignCapacityMwh.HasValue || bat.FullChargeCapacityMwh.HasValue)
                batRows.Add(new(LocalizationService.Get("Diag_Label_BatteryCapacity"), $"{FmtWh(bat.DesignCapacityMwh)} / {FmtWh(bat.FullChargeCapacityMwh)}"));
            if (bat.BatteryHealthPercent is double hp)
                batRows.Add(new(LocalizationService.Get("Diag_Label_BatteryHealth"), $"{hp:F1}%"));
            if (bat.BatteryTemperatureC is double bt)
                batRows.Add(new(LocalizationService.Get("Diag_Label_BatteryTemp"), TemperatureDisplay.Current.Format(bt, 1)));
            if (bat.BatteryVoltageMv.HasValue || bat.BatteryCurrentMa.HasValue)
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
            var rows = new List<DiagnosticRowItem>();
            if (HasValue(lec.EcChipId))
                rows.Add(new(L("Diag_Label_EcChip"), lec.EcChipId!));
            if (lec.LightingDevices is { Count: > 0 } devices)
                rows.Add(new(L("Diag_Label_LightingDevices"), string.Join(", ",
                    devices.Select(name => name.Replace("Mode Key", "Turbo Key", StringComparison.OrdinalIgnoreCase)
                        .Replace("Turbo Key", L("Turbo_Key"), StringComparison.OrdinalIgnoreCase)))));
            int? actualBrightness = lec.BrightnessSyncStatus == "Separate RGB transport"
                ? null : lec.EcPwmBrightness ?? lec.EcReportedBrightness;
            AddSetting(rows, "Brightness", actualBrightness, lec.ConfiguredRgbBrightness, value => $"{value}%");
            AddSetting(rows, "Diag_Label_BacklightTimeout", lec.EcTimeoutSeconds, lec.BacklightTimeoutSeconds,
                value => value == 0 ? L("Diag_AlwaysOn") : $"{value} s");
            if (lec.EcBacklightActive is bool active)
                rows.Add(new(L("Diag_ActiveBacklight"), active ? L("Diag_On") : L("Off")));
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
            if (expandFailures)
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

    private static PowerLimitRow ReportedEcRequestedLimitRow(string label, CpuPowerDiagnosticsSection cpu,
        string configuredPl1, string configuredPl2)
    {
        string pl1Text = FmtEcRequestedLimit(cpu.EcRequestedPl1Watts, cpu.EcRequestedPl1Raw, cpu.EcRequestedPl1Status);
        string pl2Text = FmtEcRequestedLimit(cpu.EcRequestedPl2Watts, cpu.EcRequestedPl2Raw, cpu.EcRequestedPl2Status);
        return new(label, pl1Text, pl2Text,
            Pl1Reference: cpu.EcRequestedPl1Watts is not null ? ConfiguredReference(pl1Text, configuredPl1) : null,
            Pl2Reference: cpu.EcRequestedPl2Watts is not null ? ConfiguredReference(pl2Text, configuredPl2) : null);
    }

    private static string FmtEcRequestedLimit(double? watts, ushort? raw, EramPowerReadingStatus status)
    {
        if (watts is double w)
            return $"{w:0.#} W";
        if (status == EramPowerReadingStatus.OutOfRange || raw is not null)
            return raw is ushort r ? LocalizationService.Format("Diag_OutOfRange_Raw_0", $"0x{r:X4}") : L("Diag_OutOfRange");
        return Unavailable;
    }

    private static PowerLimitRow ReportedLimitRow(string label, double? pl1, double? pl2,
        string configuredPl1, string configuredPl2)
    {
        string pl1Text = FmtWD(pl1);
        string pl2Text = FmtWD(pl2);
        return new(label, pl1Text, pl2Text,
            Pl1Reference: ConfiguredReference(pl1Text, configuredPl1),
            Pl2Reference: ConfiguredReference(pl2Text, configuredPl2));
    }

    private static string? ConfiguredReference(string reading, string configured) =>
        reading != Unavailable && configured != Unavailable && reading != configured
            ? $"{L("Diag_Configured")}: {configured}" : null;

    private Geometry? FactoryModeIcon(string mode) => mode switch
    {
        "Eco" => TryFindResource("Lucide.Leaf") as Geometry,
        "Quiet" => TryFindResource("Lucide.Wind") as Geometry,
        "Balanced" => TryFindResource("Lucide.Scale") as Geometry,
        "Performance" => TryFindResource("Lucide.Gauge") as Geometry,
        "Turbo" => TryFindResource("Lucide.Zap") as Geometry,
        _ => null
    };

    private static bool HasValue(string? value) =>
        !string.IsNullOrWhiteSpace(value) && value is not ("Unknown" or "Unavailable" or "dGPU power state unknown");

    private static void AddWatts(List<DiagnosticRowItem> rows, string label, int? watts)
    {
        if (watts.HasValue) rows.Add(new(L(label), FmtW(watts)));
    }

    private static void AddRpm(List<DiagnosticRowItem> rows, string label, int? cpu, int? gpu)
    {
        if (cpu.HasValue || gpu.HasValue) rows.Add(new(L(label), PairRpm(cpu, gpu)));
    }

    private static void AddSetting(List<DiagnosticRowItem> rows, string label, int? actual, int? configured, Func<int, string> format)
    {
        if ((actual ?? configured) is not int value) return;
        string text = format(value);
        if (actual.HasValue && configured is int setting && setting != value)
            text = $"{text} ({L("Diag_Configured")}: {format(setting)})";
        rows.Add(new(L(label), text));
    }

    private static string FormatFanBackend(string backend) => backend.Split(' ', 2)[0] switch
    {
        "NativeFanTable" => L("Diag_Firmware"),
        "FactoryReferenceHeadroom" => L("Diag_FactoryHeadroom"),
        "PercentageBoost" => L("Diag_PercentageBoost"),
        _ => L("Diag_Software")
    };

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

    private static string LocalGpuMode(string value) => L(value switch
    {
        "dGPU" => "Advanced_Optimus",
        "dGPU Only" => "dGPU_Only",
        "iGPU Only" => "iGPU_Only",
        _ => value
    });

    private static string LocalStatus(string? value) => value switch
    {
        null or "" or "Unavailable" => Unavailable,
        "Unknown" or "dGPU power state unknown" => L("Diag_Unknown"),
        "Unsupported" => L("Diag_Unsupported"),
        "Supported" => L("Diag_Supported"),
        "Supported (On)" => $"{L("Diag_Supported")} ({L("Diag_On")})",
        "Supported (Off)" => $"{L("Diag_Supported")} ({L("Off")})",
        "dGPU asleep" => L("Diag_GpuAsleep"),
        "Live EC XRAM" => L("Diag_LiveEc"),
        "Enabled" => L("Enabled"),
        "Disabled" => L("Disabled"),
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

    internal static string FormatVerifiedTemperatures(FansThermalDiagnosticsSection fans, TemperatureDisplay display)
    {
        var temperatures = new List<string>(2);
        if (fans.VerifiedCpuTemperatureC is int cpu and > 0)
            temperatures.Add($"CPU {display.Format(cpu)}");
        if (fans.VerifiedGpuTemperatureC is int gpu and > 0)
            temperatures.Add($"GPU {display.Format(gpu)}");
        return string.Join(" / ", temperatures);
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

}
