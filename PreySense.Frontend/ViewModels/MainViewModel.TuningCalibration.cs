using System;
using System.Collections.Generic;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Core.Driver;
using PreySense.Core.Configuration;
using PreySense.Core.Hardware;
using PreySense.Core.Services;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private bool _tuningEnablePending;
    private bool _updatingTuningEnabled;
    private bool _factoryTuningFlagsCached;
    private bool _hasFactoryDefaults;
    private bool _hasFactoryGpuProfiles;
    private bool _hasFactoryStaticCpuLimits;

    private void RefreshFactoryTuningFlags(TuningConfig? tuning = null)
    {
        var t = tuning ?? (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning;
        _hasFactoryDefaults = t.HasFactoryDefaults;
        _hasFactoryGpuProfiles = t.HasFactoryGpuProfiles;
        _hasFactoryStaticCpuLimits = t.HasFactoryStaticCpuLimits;
        _factoryTuningFlagsCached = true;
    }

    private void SetTuningEnabledState(bool enabled)
    {
        _updatingTuningEnabled = true;
        try { IsHardwareTuningEnabled = enabled; }
        finally { _updatingTuningEnabled = false; }
    }

    internal sealed record FactoryDefaultsCapture(
        Dictionary<string, ModeTuningConfig> Profiles,
        int? StaticCpuPl1Watts,
        int? StaticCpuPl2Watts,
        int? GpuBaselineWatts = null,
        bool? Erm4GpuProfilesSupported = null);

    private object? _factoryCaptureSync;
    private Task? _factoryCaptureTask;
    internal Task TuningEnableTask { get; private set; } = Task.CompletedTask;
    internal Func<FactoryDefaultsCapture>? CaptureTuningDefaults { get; set; }

    internal Task CaptureMissingFactoryDefaultsAsync()
    {
        lock (LazyInitializer.EnsureInitialized(ref _factoryCaptureSync))
        {
            // Startup and other callers share one capture, including its failure result.
            if (_factoryCaptureTask is { IsCompleted: false }) return _factoryCaptureTask;
            return _factoryCaptureTask = CaptureMissingFactoryDefaultsCoreAsync();
        }
    }

    private bool HasCompleteFactoryDefaults(TuningConfig tuning) =>
        tuning.HasFactoryDefaultsFor(SupportedPowerModes) && tuning.HasFactoryStaticCpuLimits;

    private async Task CaptureMissingFactoryDefaultsCoreAsync()
    {
        if (_disposed || HasCompleteFactoryDefaults(TuningStore.GetCurrent().Tuning)) return;
        bool gateHeld = false;
        bool busyChanged = false;
        bool wasBusy = IsBusy;
        try
        {
            if (!await TryEnterModeSwitchGateAsync()) return;
            gateHeld = true;
            if (HasCompleteFactoryDefaults(TuningStore.GetCurrent().Tuning)) return;
            wasBusy = IsBusy;
            IsBusy = true;
            busyChanged = true;
            CancelPendingModeSwitch();
            var capture = await Task.Run(CaptureDefaultsWithDriverAsync);
            if (_disposed) return;
            var capturedTuning = new TuningConfig
            {
                FactoryDefaults = capture.Profiles,
                FactoryStaticCpuPl1Watts = capture.StaticCpuPl1Watts,
                FactoryStaticCpuPl2Watts = capture.StaticCpuPl2Watts,
                Erm4GpuProfilesSupported = capture.Erm4GpuProfilesSupported
            };
            if (!HasCompleteFactoryDefaults(capturedTuning))
                throw new InvalidOperationException("Factory defaults are incomplete.");
            // Commit the complete fresh capture together. Missing optional readings stay null,
            // rather than inheriting metadata from an earlier capture.
            var saved = await Task.Run(() =>
            {
                TuningStore.Update(cfg =>
                {
                    cfg.Tuning.FactoryDefaults = capture.Profiles;
                    cfg.Tuning.Erm4GpuProfilesSupported = capturedTuning.HasFactoryGpuProfiles;
                    cfg.Tuning.GpuBasePowerWatts = cfg.Tuning.Erm4GpuProfilesSupported == true ? capture.GpuBaselineWatts : null;
                    if (cfg.Tuning.Erm4GpuProfilesSupported == false)
                    {
                        foreach (var profile in cfg.Tuning.FactoryDefaults.Values)
                            profile.GpuWatts = null;
                    }
                    cfg.Tuning.FactoryStaticCpuPl1Watts = capture.StaticCpuPl1Watts;
                    cfg.Tuning.FactoryStaticCpuPl2Watts = capture.StaticCpuPl2Watts;
                    cfg.General.HardwareTuningEnabled = true;
                });
                return TuningStore.GetCurrent();
            });
            if (_disposed) return;
            RefreshFactoryTuningFlags(saved.Tuning);
            void NotifyCalibrated()
            {
                GpuBasePowerWatts = saved.Tuning.GpuBasePowerWatts;
                LoadTuningProfilesFromJson(saved);
                OnPropertyChanged(nameof(IsGpuProfileTuningAvailable));
                OnPropertyChanged(nameof(IsModeGpuPowerTuningAvailable));
                if (saved.General.HardwareTuningEnabled && HasCompleteFactoryDefaults(saved.Tuning))
                    SetTuningEnabledState(true);
            }
            if (_dispatcher == null || _dispatcher.CheckAccess())
                NotifyCalibrated();
            else
                await _dispatcher.InvokeAsync(NotifyCalibrated);
        }
        catch (Exception ex)
        {
            SetTuningEnabledState(false);
            DiagnosticMessage = $"Could not capture factory defaults: {ex.Message}";
        }
        finally
        {
            if (gateHeld)
            {
                if (busyChanged) IsBusy = wasBusy;
                ExitModeSwitchGate();
            }
        }
    }

    private async Task InitializeTuningAndSessionAsync()
    {
        string? captureFailure = null;
        if (_hw is not MockHardwareService)
        {
            await _applicationReady.Task;
            if (_disposed) return;
            await CaptureMissingFactoryDefaultsAsync();
            await CaptureGpuBaselineOnceAsync();
            if (!HasCompleteFactoryDefaults(TuningStore.GetCurrent().Tuning))
                captureFailure = DiagnosticMessage;
        }
        if (_disposed) return;
        var config = TuningStore.GetCurrent();
        // Older releases enabled the calibrated editor without persisting the legacy enable flag.
        SetTuningEnabledState(HasCompleteFactoryDefaults(config.Tuning));
        await InitializeSessionAsync();
        if (!_disposed && !string.IsNullOrEmpty(captureFailure))
            DiagnosticMessage = $"{DiagnosticMessage} {captureFailure}".Trim();
    }

    private async Task<FactoryDefaultsCapture> CaptureDefaultsWithDriverAsync()
    {
        if (CaptureTuningDefaults is not null) return CaptureTuningDefaults();
        var backend = CpuDriverRuntime.Backend ?? throw new InvalidOperationException(CpuDriverRuntime.Status);
        int? gpuBaselineWatts = null;
        if (backend.IsInitialized && AcerErm4Table.EnsureResolved(backend, out _))
        {
            gpuBaselineWatts = GpuBasePowerWatts;
            if (gpuBaselineWatts is null)
            {
                using var lease = await HardwareOperationGate.EnterGpuBaselineCaptureAsync();
                gpuBaselineWatts = ReadGpuBaseline();
            }
        }
        var calibration = new DriverFactoryCalibration(backend, backend);
        var profiles = calibration.Capture(gpuBaselineWatts, new TuningModeController(this));
        return new(profiles, calibration.StaticCpuPl1Watts, calibration.StaticCpuPl2Watts,
            gpuBaselineWatts, calibration.CapturedGpuProfiles);
    }

    private async Task EnableTuningAsync()
    {
        if (_tuningEnablePending) return;
        _tuningEnablePending = true;
        bool gateHeld = false;
        try
        {
            if (!await TryEnterModeSwitchGateAsync())
            {
                SetTuningEnabledState(false);
                try { TuningStore.Update(cfg => cfg.General.HardwareTuningEnabled = false); } catch { }
                DiagnosticMessage = "Tuning stays off — PreySense is shutting down.";
                return;
            }
            gateHeld = true;

            if (!HasCompleteFactoryDefaults(await Task.Run(() => TuningStore.GetCurrent().Tuning)))
            {
                SetTuningEnabledState(false);
                try { await Task.Run(() => TuningStore.Update(cfg => cfg.General.HardwareTuningEnabled = false)); } catch { }
                DiagnosticMessage = "Tuning stays off until factory defaults are ready.";
                return;
            }
            await Task.Run(() => TuningStore.Update(cfg => cfg.General.HardwareTuningEnabled = true));
            SetTuningEnabledState(true);
            DiagnosticMessage = "Tuning enabled.";
        }
        catch (Exception ex)
        {
            SetTuningEnabledState(false);
            try { TuningStore.Update(cfg => cfg.General.HardwareTuningEnabled = false); } catch { }
            DiagnosticMessage = $"Tuning stays off: {ex.Message}";
        }
        finally
        {
            if (gateHeld) ExitModeSwitchGate();
            _tuningEnablePending = false;
        }
    }

    private static string TuningModeName(int index) => index switch
    {
        0 => "Eco", 1 => "Quiet", 2 => "Balanced", 3 => "Performance", 4 => "Turbo",
        _ => throw new ArgumentOutOfRangeException(nameof(index))
    };

    internal ModeTuningConfig SavedTuningMode(int index, TuningConfig? tuning = null)
    {
        var t = tuning ?? (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning;
        return index switch { 0 => t.Eco, 1 => t.Quiet, 2 => t.Balanced,
            3 => t.Performance, 4 => t.Turbo, _ => throw new ArgumentOutOfRangeException(nameof(index)) };
    }

    internal ModeTuningConfig TuningEditorMode(int index, TuningConfig? tuning = null)
    {
        var t = tuning ?? (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning;
        var saved = SavedTuningMode(index, t);
        var factory = FactoryTuningMode(index, t);
        return new ModeTuningConfig
        {
            CpuPl1Watts = saved.CpuPl1Watts ?? factory?.CpuPl1Watts,
            CpuPl2Watts = saved.CpuPl2Watts ?? factory?.CpuPl2Watts,
            TauSeconds = saved.TauSeconds ?? factory?.TauSeconds,
            CpuBoost = saved.CpuBoost ?? factory?.CpuBoost,
            CpuBoostMode = saved.EffectiveCpuBoostMode ?? factory?.EffectiveCpuBoostMode,
            GpuWatts = saved.GpuWatts ?? factory?.GpuWatts,
            GpuPowerCapWatts = saved.GpuPowerCapWatts,
            ApplyCpuLimits = saved.ApplyCpuLimits,
            ApplyGpuLimits = saved.ApplyGpuLimits,
            ApplyCpuBoost = saved.ApplyCpuBoost,
            ApplyWindowsPowerMode = saved.ApplyWindowsPowerMode,
            WindowsPowerMode = saved.WindowsPowerMode
        };
    }


    internal ModeTuningConfig? FactoryTuningMode(int index, TuningConfig? tuning = null) =>
        (tuning ?? (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning)
            .FactoryDefaults.GetValueOrDefault(TuningModeName(index));

    /// <summary>GPU offset tuning requires verified ERM4 profiles.</summary>
    public bool IsGpuProfileTuningAvailable =>
        _factoryTuningFlagsCached && TuningConfigurationReader is null && TuningConfigurationStore is null
            ? _hasFactoryGpuProfiles
            : (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning.HasFactoryGpuProfiles;
}
