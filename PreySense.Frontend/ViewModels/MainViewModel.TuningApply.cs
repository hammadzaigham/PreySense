using System;
using System.Threading.Tasks;
using PreySense.Core.Configuration;
using PreySense.Core.Driver;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    internal readonly record struct DriverTuningRequest(byte Mode, int Pl1, int Pl2, int Tau,
        bool ApplyCpuLimits = true, bool RestoreMsrToStaticFloor = false, int? GpuPowerCapWatts = null, bool ManageGpuPowerCap = false, bool AllowGpuWake = false);
    internal readonly record struct DriverTuningResult(bool Success, string Status, bool RecheckPowerMode = false);
    // Allows regression tests to exercise the same automatic/manual orchestration without hardware writes.
    internal Func<DriverTuningRequest, DriverTuningResult>? DriverTuningExecutor { get; set; }
    internal Func<PreySenseConfig>? TuningConfigurationReader { get; set; }
    internal ConfigurationService? TuningConfigurationStore { get; set; }
    // Prefer an explicit test store, then ProfileManager's test override, then the process singleton.
    private ConfigurationService TuningStore =>
        TuningConfigurationStore ?? ProfileManager.ConfigurationStore ?? ConfigurationService.Instance;

    private TuningConfig ReadTuningSettings() =>
        TuningConfigurationReader?.Invoke().Tuning ?? TuningStore.GetTuningSettings();

    private void LoadTuningProfilesFromJson(PreySenseConfig? initialConfig = null)
    {
        var t = initialConfig != null && TuningConfigurationStore == null && ProfileManager.ConfigurationStore == null
            ? initialConfig.Tuning
            : TuningStore.GetTuningSettings();
        RefreshFactoryTuningFlags(t);
        LoadAdapterPowerLimitFromConfig(t.AdapterPowerLimitWatts);

        void ApplyEditor(int index, Action<ModeTuningConfig> assign)
        {
            // Prefer saved values, then factory fallbacks — never invent 0W drafts.
            assign(TuningEditorMode(index, t));
        }

        ApplyEditor(0, d =>
        {
            CustomEcoPl1 = d.CpuPl1Watts ?? CustomEcoPl1; CustomEcoPl2 = d.CpuPl2Watts ?? CustomEcoPl2;
            CustomEcoTau = d.TauSeconds ?? CustomEcoTau;
            CustomEcoCpuBoost = d.EffectiveCpuBoostMode ?? CustomEcoCpuBoost;
        });
        ApplyEditor(1, d =>
        {
            CustomQuietPl1 = d.CpuPl1Watts ?? CustomQuietPl1; CustomQuietPl2 = d.CpuPl2Watts ?? CustomQuietPl2;
            CustomQuietTau = d.TauSeconds ?? CustomQuietTau;
            CustomQuietCpuBoost = d.EffectiveCpuBoostMode ?? CustomQuietCpuBoost;
        });
        ApplyEditor(2, d =>
        {
            CustomBalancedPl1 = d.CpuPl1Watts ?? CustomBalancedPl1; CustomBalancedPl2 = d.CpuPl2Watts ?? CustomBalancedPl2;
            CustomBalancedTau = d.TauSeconds ?? CustomBalancedTau;
            CustomBalancedCpuBoost = d.EffectiveCpuBoostMode ?? CustomBalancedCpuBoost;
        });
        ApplyEditor(3, d =>
        {
            CustomPerfPl1 = d.CpuPl1Watts ?? CustomPerfPl1; CustomPerfPl2 = d.CpuPl2Watts ?? CustomPerfPl2;
            CustomPerfTau = d.TauSeconds ?? CustomPerfTau;
            CustomPerfCpuBoost = d.EffectiveCpuBoostMode ?? CustomPerfCpuBoost;
        });
        ApplyEditor(4, d =>
        {
            CustomTurboPl1 = d.CpuPl1Watts ?? CustomTurboPl1; CustomTurboPl2 = d.CpuPl2Watts ?? CustomTurboPl2;
            CustomTurboTau = d.TauSeconds ?? CustomTurboTau;
            CustomTurboCpuBoost = d.EffectiveCpuBoostMode ?? CustomTurboCpuBoost;
        });
    }

    private sealed class TuningModeController(MainViewModel owner) : IAcerPowerModeController
    {
        public bool TryGetAcerPowerMode(out byte mode)
        {
            try
            {
                // This path requires the production service's live WMI readback.
                return owner._hw.TryGetPowerMode(out mode) && mode is 0 or 1 or 4 or 5 or 6;
            }
            catch { mode = 0; return false; }
        }
        public bool SetAcerPowerMode(byte mode) => owner._hw.SetPowerMode(mode);
        public bool SupportsAcerPowerMode(byte mode) => owner._hw.IsPowerModeSupported(mode);
        public bool CanSelectAcerPowerMode(byte mode) => ProfileManager.IsModeAvailableForPowerSource(
            mode, owner._hw.GetPowerSource(), owner._hw.GetSupportedPowerModes());
    }

    private DriverTuningResult ExecuteDriverTuning(DriverTuningRequest request)
    {
        if (request.Mode is not (0 or 1 or 4 or 5 or 6))
            return new(false, "Invalid power mode.");
        if (!request.ApplyCpuLimits)
            return new(false, "Turn on CPU limits, GPU limits, or CPU boost first.");
        int maxCpuWatts = request.RestoreMsrToStaticFloor ? 1000 : CpuPowerLimitConfiguration.MaxPowerLimitWatts;
        if (request.ApplyCpuLimits &&
            (request.Pl1 < CpuPowerLimitConfiguration.MinPowerLimitWatts || request.Pl1 > maxCpuWatts
                || request.Pl2 < CpuPowerLimitConfiguration.MinPowerLimitWatts || request.Pl2 > maxCpuWatts
                || request.Tau is < 0 or > 449))
            return new(false, "CPU limits are out of range.");
        if (DriverTuningExecutor is not null) return DriverTuningExecutor(request);
        var backend = CpuDriverRuntime.Backend;
        var cpu = CpuDriverRuntime.PowerLimits;
        if (backend is null || cpu is null)
            return new(false, CpuDriverRuntime.Status);
        ulong mchbar = 0;
        if (request.ApplyCpuLimits && !backend.TryReadMchbar(out mchbar))
            return new(false, "Could not find CPU power registers.");

        if (request.ApplyCpuLimits)
        {
            // EC transitions reload CPU limits, so CPU registers must be written last.
            var tuning = TuningStore.GetTuningSettings();
            var result = cpu.ExecuteCombinedTransaction(
                mchbar, request.Pl1, request.Pl2, true, request.Tau,
                tuning.FactoryStaticCpuPl1Watts, tuning.FactoryStaticCpuPl2Watts,
                restoreMsrToStaticFloor: request.RestoreMsrToStaticFloor);
            if (!result.Success)
                return new(false, result.Status);
        }

        return new(true, "Applied and read back successfully.");
    }

    private bool TrySwitchFirmwareMode(byte mode)
    {
        if (!_hw.TrySetConfirmedPowerMode(mode)) return false;
        InvalidateFanOwnershipAfterFirmwareModeSwitch();
        return true;
    }

    internal DriverTuningResult ApplySavedDriverTuning(byte mode, bool manageGpuPowerCap = true,
        bool applySavedCpuLimits = true)
    {
        var tuning = ReadTuningSettings();
        var profile = ProfileForMode(tuning, mode);
        bool applyCpuLimits = applySavedCpuLimits && profile.ApplyCpuLimits;
        int? gpuPowerCap = profile.GpuPowerCapWatts;
        if (!TrySwitchFirmwareMode(mode))
            return new(false, "Could not switch and confirm Acer mode.");
        // Capture ownership before a GPU release can clear it. Recheck the mode after
        // potentially long driver transactions, even when the new cap is disabled.
        bool recheck = applyCpuLimits || HasActiveGpuPowerCap || (manageGpuPowerCap && gpuPowerCap.HasValue);
        return ExecuteRequestedTuning(new(mode,
            profile.CpuPl1Watts ?? 0, profile.CpuPl2Watts ?? 0, profile.TauSeconds ?? 0,
            ApplyCpuLimits: applyCpuLimits, GpuPowerCapWatts: gpuPowerCap, ManageGpuPowerCap: manageGpuPowerCap))
            with { RecheckPowerMode = recheck };
    }

    internal DriverTuningResult RestoreSavedPowerMode(byte mode)
    {
        try
        {
            if (IsHardwareTuningEnabled) return ApplySavedDriverTuning(mode);
            if (!TrySwitchFirmwareMode(mode))
                return new(false, "Could not switch Acer mode.");
            return new(true, "Acer mode restored.");
        }
        catch (Exception ex) { return new(false, ex.Message); }
    }

    partial void OnIsHardwareTuningEnabledChanged(bool value)
    {
        if (_updatingTuningEnabled) return;
        if (!value)
        {
            CancelDeferredGpuPowerCap();
            try
            {
                ClearUserTuningProfilesKeepFactory();
                TuningStore.Update(cfg => cfg.General.HardwareTuningEnabled = false);
            }
            catch (Exception ex) { DiagnosticMessage = $"Could not save tuning setting: {ex.Message}"; }
            ResetAllTuningEditorsToFactory();
            DiagnosticMessage = "Tuning disabled.";
            return;
        }
        // Enabling only flips the flag; factory capture happens at startup, never here.
        SetTuningEnabledState(false);
        if (_tuningEnablePending) return;
        TuningEnableTask = EnableTuningAsync();
    }

    private void ClearUserTuningProfilesKeepFactory()
    {
        TuningStore.Update(cfg =>
        {
            foreach (var profile in new[] { cfg.Tuning.Eco, cfg.Tuning.Quiet, cfg.Tuning.Balanced, cfg.Tuning.Performance, cfg.Tuning.Turbo })
            {
                profile.CpuPl1Watts = null;
                profile.CpuPl2Watts = null;
                profile.TauSeconds = null;
                profile.CpuBoost = null;
                profile.CpuBoostMode = null;
                profile.ApplyCpuBoost = false;
                profile.ApplyCpuProcessorPolicy = false;
                profile.CpuPCoreMaxFrequencyMhz = null;
                profile.CpuECoreMaxFrequencyMhz = null;
                profile.GpuWatts = null;
                profile.GpuPowerCapWatts = null;
                profile.ApplyCpuLimits = false;
                profile.ApplyGpuLimits = false;
            }
        });
        RefreshFactoryTuningFlags();
    }

    private void ResetAllTuningEditorsToFactory()
    {
        for (int i = 0; i < 5; i++)
            ResetModeToCapturedFactoryDefaults(i);
    }

    internal async Task<bool> ApplyTuningProfileAsync(byte mode, int pl1, int pl2, int tau,
        bool persist,
        bool applyCpuLimits = true, bool persistApplySwitches = true,
        bool restoreMsrToStaticFloor = false,
        bool applyCpuBoost = false,
        int? gpuPowerCapWatts = null, bool manageGpuPowerCap = false)
    {
        if (!IsHardwareTuningEnabled || IsBusy)
        {
            DiagnosticMessage = IsBusy ? "Tuning is busy. Try again in a moment." : "Tuning is unavailable until factory defaults are ready.";
            AppLogger.Error($"[Tuning] {DiagnosticMessage}");
            return false;
        }
        bool hasPowerCapOperation = manageGpuPowerCap && (gpuPowerCapWatts.HasValue || HasActiveGpuPowerCap);
        if (!applyCpuLimits && !hasPowerCapOperation && applyCpuBoost)
            return await ApplyCpuBoostOnlyAsync(mode, persist, persistApplySwitches);
        if (!applyCpuLimits && !hasPowerCapOperation)
        {
            if (!persist) { DiagnosticMessage = "Turn on CPU limits, GPU limits, or CPU boost first."; return false; }
            if (!await TryEnterModeSwitchGateAsync()) return false;
            IsBusy = true;
            try
            {
                var store = TuningStore;
                await Task.Run(() => store.Update(cfg =>
                {
                    var profile = ProfileForMode(cfg.Tuning, mode);
                    profile.ApplyCpuLimits = profile.ApplyCpuBoost = false;
                    if (manageGpuPowerCap)
                    {
                        profile.GpuPowerCapWatts = null;
                        profile.ApplyGpuLimits = false;
                    }
                }));
                DiagnosticMessage = "Saved. Disabled tuning sections were skipped.";
                return true;
            }
            catch (Exception ex) { DiagnosticMessage = $"Could not save tuning: {ex.Message}"; return false; }
            finally { IsBusy = false; ExitModeSwitchGate(); }
        }
        CancelPendingModeSwitch();
        if (!await TryEnterModeSwitchGateAsync())
        {
            DiagnosticMessage = "Tuning stays off — PreySense is shutting down.";
            return false;
        }
        IsBusy = true;
        try
        {
            if (manageGpuPowerCap && gpuPowerCapWatts.HasValue && await Task.Run(() => _hw.CurrentPowerMode) != mode)
            {
                DiagnosticMessage = "Select this Acer mode before applying its GPU power limit.";
                return false;
            }
            var applied = await Task.Run(() => ExecuteRequestedTuning(new(mode, pl1, pl2, tau,
                applyCpuLimits, restoreMsrToStaticFloor, gpuPowerCapWatts, manageGpuPowerCap, AllowGpuWake: !IsGpuIgpuOnlyActive)));
            if (!applied.Success) throw new InvalidOperationException(applied.Status);
            ActivePowerMode = await Task.Run(() => _hw.CurrentPowerMode);
            UpdateModeName(ActivePowerMode);
            NotifyModeSelectionsChanged();
            bool boostOk = !applyCpuBoost || ActivePowerMode != mode || CpuBoostWriter is null || await WriteCpuBoostAsync(mode);
            if (persist)
            {
                int boost = CpuBoostModeForMode(mode);
                bool saveCpu = persistApplySwitches && applyCpuLimits;
                var store = TuningStore;
                await Task.Run(() => store.Update(cfg =>
                {
                    var profile = ProfileForMode(cfg.Tuning, mode);
                    profile.ApplyCpuLimits = saveCpu;
                    profile.CpuPl1Watts = pl1; profile.CpuPl2Watts = pl2; profile.TauSeconds = tau;
                    if (manageGpuPowerCap)
                    {
                        profile.ApplyGpuLimits = persistApplySwitches && gpuPowerCapWatts.HasValue;
                        profile.GpuPowerCapWatts = persistApplySwitches ? gpuPowerCapWatts : null;
                    }
                    profile.ApplyCpuBoost = persistApplySwitches && applyCpuBoost;
                    if (applyCpuBoost)
                    {
                        profile.CpuBoostMode = boost;
                        profile.CpuBoost = boost > 0;
                    }
                }));
            }
            InvalidateSoftwareCpuThermalLimitCache();
            DiagnosticMessage = boostOk
                ? (persist ? "Applied and saved." : "Applied and read back successfully.")
                : "Applied, but CPU boost failed.";
            AppLogger.Log($"[Tuning] {DiagnosticMessage}");
            return boostOk;
        }
        catch (Exception ex)
        {
            DiagnosticMessage = ex.Message.StartsWith("Apply failed", StringComparison.OrdinalIgnoreCase)
                ? ex.Message
                : $"Could not apply: {ex.Message}";
            AppLogger.Error($"[Tuning] {ex}");
            try { ActivePowerMode = await Task.Run(() => _hw.CurrentPowerMode); UpdateModeName(ActivePowerMode); NotifyModeSelectionsChanged(); } catch { }
            return false;
        }
        finally { IsBusy = false; ExitModeSwitchGate(); }
    }
}
