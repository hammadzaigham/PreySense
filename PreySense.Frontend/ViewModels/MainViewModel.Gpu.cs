using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using PreySense.Core.Driver;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Gpu;
using PreySense.Helpers;

namespace PreySense.Frontend.ViewModels
{
    public partial class MainViewModel
    {
        private int _gpuSwitchInProgress;
        private int _gpuDisplayRevision;
        private bool _isGpuDetectionPending;
        private bool? _isBiosMuxSupported;
        private int? _firmwareGpuMuxMode;
        private bool? _isDdsAvailable;
        private DdsStatus? _lastDdsStatus;
        private bool? _wasDdsSupported;
        private bool _nvidiaAdapterPresent;
        private bool _ddsInitializationMayRecover;
        private int _biosMuxProbeStarted;
        private int _bootGpuRecoveryStarted;
        private int? _nvidiaRestorePollMaxAttempts;
        private int? _nvidiaRestorePollDelayMs;
        private int? _gpuAdapterRefreshMaxAttempts;
        private int? _gpuModeConfirmMaxAttempts;
        private int? _gpuReconcileMaxAttempts;
        private int? _gpuReconcileDelayMs;

        internal int NvidiaRestorePollMaxAttempts { get => _nvidiaRestorePollMaxAttempts ?? 40; set => _nvidiaRestorePollMaxAttempts = value; }
        internal int NvidiaRestorePollDelayMs { get => _nvidiaRestorePollDelayMs ?? 250; set => _nvidiaRestorePollDelayMs = value; }
        internal int GpuAdapterRefreshMaxAttempts { get => _gpuAdapterRefreshMaxAttempts ?? 12; set => _gpuAdapterRefreshMaxAttempts = value; }
        internal int GpuModeConfirmMaxAttempts { get => _gpuModeConfirmMaxAttempts ?? 20; set => _gpuModeConfirmMaxAttempts = value; }
        internal int GpuReconcileMaxAttempts { get => _gpuReconcileMaxAttempts ?? 20; set => _gpuReconcileMaxAttempts = value; }
        internal int GpuReconcileDelayMs { get => _gpuReconcileDelayMs ?? 500; set => _gpuReconcileDelayMs = value; }
        internal Task? LastGpuReconcileTask { get; private set; }

        // GPU Power Target & Driver Hardware Controls
        [ObservableProperty] private int? _gpuBasePowerWatts;
        [ObservableProperty]
        [NotifyPropertyChangedFor(nameof(IsGpuOptimusActive))]
        [NotifyPropertyChangedFor(nameof(IsGpuAutoActive))]
        [NotifyPropertyChangedFor(nameof(IsGpuNvidiaOnlyActive))]
        [NotifyPropertyChangedFor(nameof(IsGpuEnduranceActive))]
        [NotifyPropertyChangedFor(nameof(IsGpuStandardActive))]
        [NotifyPropertyChangedFor(nameof(IsGpuUltimateActive))]
        [NotifyPropertyChangedFor(nameof(IsGpuAdvancedOptimusActive))]
        private int _activeGpuMuxMode = -1; // 0 = Optimus (iGPU), 1 = Automatic (Auto DDS), 2 = NVIDIA GPU Only (dGPU)
        [ObservableProperty] private string _gpuMuxModeName = "—";
        [ObservableProperty]
        [NotifyPropertyChangedFor(nameof(IsGpuEnduranceActive))]
        [NotifyPropertyChangedFor(nameof(IsGpuStandardActive))]
        [NotifyPropertyChangedFor(nameof(IsGpuUltimateActive))]
        [NotifyPropertyChangedFor(nameof(GpuModeTileColumns))]
        [NotifyPropertyChangedFor(nameof(IsGpuOptimusActive))]
        [NotifyPropertyChangedFor(nameof(IsGpuAutoActive))]
        [NotifyPropertyChangedFor(nameof(IsGpuNvidiaOnlyActive))]
        [NotifyPropertyChangedFor(nameof(IsGpuAdvancedOptimusActive))]
        [NotifyPropertyChangedFor(nameof(ShowAutoTile))]
        [NotifyPropertyChangedFor(nameof(ShowDdsGpuTiles))]
        [NotifyPropertyChangedFor(nameof(ShowIgpuOnlyTile))]
        [NotifyPropertyChangedFor(nameof(ShowBiosDiscreteGpuTile))]
        [NotifyPropertyChangedFor(nameof(ShowGpuModeSection))]
        [NotifyPropertyChangedFor(nameof(GpuCapabilities))]
        [NotifyPropertyChangedFor(nameof(IsAutoTileEnabled))]
        [NotifyPropertyChangedFor(nameof(IsIgpuOnlyTileEnabled))]
        [NotifyPropertyChangedFor(nameof(IsOptimusTileEnabled))]
        [NotifyPropertyChangedFor(nameof(IsAdvancedOptimusTileEnabled))]
        [NotifyPropertyChangedFor(nameof(IsBiosDiscreteTileEnabled))]
        [NotifyPropertyChangedFor(nameof(AutoTileTooltip))]
        [NotifyPropertyChangedFor(nameof(IgpuOnlyTileTooltip))]
        [NotifyPropertyChangedFor(nameof(OptimusTileTooltip))]
        [NotifyPropertyChangedFor(nameof(AdvancedOptimusTileTooltip))]
        [NotifyPropertyChangedFor(nameof(BiosDiscreteTileTooltip))]
        private bool _isBiosDiscreteGpuActive;

        [ObservableProperty]
        [NotifyPropertyChangedFor(nameof(ShowAutoTile))]
        [NotifyPropertyChangedFor(nameof(ShowIgpuOnlyTile))]
        [NotifyPropertyChangedFor(nameof(ShowDdsGpuTiles))]
        [NotifyPropertyChangedFor(nameof(ShowBiosDiscreteGpuTile))]
        [NotifyPropertyChangedFor(nameof(ShowGpuModeSection))]
        [NotifyPropertyChangedFor(nameof(IsGpuIgpuOnlyActive))]
        [NotifyPropertyChangedFor(nameof(GpuModeTileColumns))]
        [NotifyPropertyChangedFor(nameof(GpuCapabilities))]
        [NotifyPropertyChangedFor(nameof(IsAutoTileEnabled))]
        [NotifyPropertyChangedFor(nameof(IsIgpuOnlyTileEnabled))]
        [NotifyPropertyChangedFor(nameof(IsOptimusTileEnabled))]
        [NotifyPropertyChangedFor(nameof(IsAdvancedOptimusTileEnabled))]
        [NotifyPropertyChangedFor(nameof(IsBiosDiscreteTileEnabled))]
        [NotifyPropertyChangedFor(nameof(AutoTileTooltip))]
        [NotifyPropertyChangedFor(nameof(IgpuOnlyTileTooltip))]
        [NotifyPropertyChangedFor(nameof(OptimusTileTooltip))]
        [NotifyPropertyChangedFor(nameof(AdvancedOptimusTileTooltip))]
        [NotifyPropertyChangedFor(nameof(BiosDiscreteTileTooltip))]
        private bool? _nvidiaDisplayDisabled;

        partial void OnNvidiaDisplayDisabledChanged(bool? value) => NotifyGpuPowerCapAvailabilityChanged();

        public GpuModeCapabilities GpuCapabilities => GpuModeCapabilityEvaluator.Evaluate(
            isPending: _isGpuDetectionPending,
            isSwitchInProgress: System.Threading.Volatile.Read(ref _gpuSwitchInProgress) != 0,
            isBiosDiscreteActive: IsBiosDiscreteGpuActive,
            isBiosMuxSupported: _isBiosMuxSupported,
            isDdsAvailable: _isDdsAvailable,
            ddsStatus: _lastDdsStatus,
            wasDdsSupported: _wasDdsSupported,
            nvidiaDisplayDisabled: NvidiaDisplayDisabled,
            nvidiaAdapterPresent: Volatile.Read(ref _nvidiaAdapterPresent),
            ddsInitializationMayRecover: Volatile.Read(ref _ddsInitializationMayRecover));

        public bool IsGpuDetectionPending => _isGpuDetectionPending;
        public bool? IsDdsHardwareSupported => GpuCapabilities.IsDdsSupported;
        public bool? IsBiosMuxHardwareSupported => GpuCapabilities.IsBiosMuxSupported;
        public bool IsGpuIgpuOnlyActive => NvidiaDisplayDisabled == true;
        public bool ShowAutoTile => true;
        public bool ShowIgpuOnlyTile => true;
        public bool ShowDdsGpuTiles => true;
        public bool ShowBiosDiscreteGpuTile => true;
        public bool ShowGpuModeSection => true;
        public bool IsAutoTileEnabled => GpuCapabilities.Auto.IsEnabled;
        public bool IsIgpuOnlyTileEnabled => GpuCapabilities.IgpuOnly.IsEnabled;
        public bool IsOptimusTileEnabled => GpuCapabilities.Optimus.IsEnabled;
        public bool IsAdvancedOptimusTileEnabled => GpuCapabilities.AdvancedOptimus.IsEnabled;
        public bool IsBiosDiscreteTileEnabled => GpuCapabilities.DgpuOnly.IsEnabled;
        public string? AutoTileTooltip => GpuCapabilities.Auto.Reason;
        public string? IgpuOnlyTileTooltip => GpuCapabilities.IgpuOnly.Reason;
        public string? OptimusTileTooltip => GpuCapabilities.Optimus.Reason;
        public string? AdvancedOptimusTileTooltip => GpuCapabilities.AdvancedOptimus.Reason;
        public string? BiosDiscreteTileTooltip => GpuCapabilities.DgpuOnly.Reason;
        public int GpuModeTileColumns => 5;

        // GPU selection flags (0=Optimus, 1=Automatic, 2=NVIDIA Only)
        public bool IsGpuEnduranceActive => !IsBiosDiscreteGpuActive && ActiveGpuMuxMode == 0;
        public bool IsGpuStandardActive => !IsBiosDiscreteGpuActive && ActiveGpuMuxMode == 1;
        public bool IsGpuUltimateActive => !IsBiosDiscreteGpuActive && ActiveGpuMuxMode == 2;
        public bool IsGpuOptimusActive => !IsBiosDiscreteGpuActive && ActiveGpuMuxMode == 0;
        public bool IsGpuAutoActive => !IsBiosDiscreteGpuActive && ActiveGpuMuxMode == 1;
        public bool IsGpuNvidiaOnlyActive => !IsBiosDiscreteGpuActive && ActiveGpuMuxMode == 2;
        public bool IsGpuAdvancedOptimusActive => ActiveGpuMuxMode == 2 && !IsBiosDiscreteGpuActive;
        partial void OnIsBiosDiscreteGpuActiveChanged(bool value)
        {
            if (value)
                GpuMuxModeName = "dGPU Only";
        }

        private (bool biosDiscrete, DdsStatus? dds, bool? nvidiaDisabled) ReadGpuDisplayState(bool passive,
            bool allowKnownPolicyProbe = true)
        {
            try
            {
                if (_hw.IsBiosDiscreteGpuActive)
                {
                    _isBiosMuxSupported = true;
                    return (true, null, null);
                }
            }
            catch (Exception ex) { AppLogger.Error($"GPU topology read failed: {ex.Message}"); }

            bool? disabled = ReadWindowsNvidiaDisplayState();
            if (disabled == true) return (false, null, true);
            if (!allowKnownPolicyProbe && HasKnownDdsSelection(_lastDdsStatus))
                return (false, _lastDdsStatus, disabled);
            // DDS reads the display policy, not GPU sensor telemetry. Retain the last
            // confirmed selection on a transient background read failure.

            DdsStatus? dds = ReadLiveDdsStatus();
            if (passive && dds == null)
                dds = _lastDdsStatus;
            return (!HasKnownDdsSelection(dds) && ReadFirmwareDiscrete(), dds, disabled);
        }

        private bool? ReadWindowsNvidiaDisplayState()
        {
            bool? disabled = _hw.ReadNvidiaDisplayDisabled();
            Volatile.Write(ref _nvidiaAdapterPresent, disabled.HasValue || _hw.HasSingleNvidiaDisplayAdapter());
            return disabled;
        }

        private void ApplyGpuDisplayState(bool biosDiscrete, DdsStatus? dds, bool? nvidiaDisabled)
        {
            if (biosDiscrete) _isBiosMuxSupported = true;
            IsBiosDiscreteGpuActive = biosDiscrete;
            NvidiaDisplayDisabled = nvidiaDisabled;
            ApplyDdsStatus(dds);
            NotifyGpuCapabilitiesChanged();
            if (_isBiosMuxSupported == null && _hw is ProductionHardwareService &&
                System.Threading.Interlocked.CompareExchange(ref _biosMuxProbeStarted, 1, 0) == 0)
            {
                _ = ProbeBiosMuxSupportOnceAsync();
            }
        }

        private async Task ProbeBiosMuxSupportOnceAsync()
        {
            try
            {
                int? muxMode = await Task.Run(_hw.GetGpuMuxMode);
                if (_disposed) return;
                void Apply()
                {
                    if (_disposed) return;
                    _firmwareGpuMuxMode = muxMode;
                    _isBiosMuxSupported = muxMode.HasValue;
                    NotifyGpuCapabilitiesChanged();
                }
                if (_dispatcher == null || _dispatcher.CheckAccess())
                    Apply();
                else if (!_dispatcher.HasShutdownStarted)
                    await _dispatcher.InvokeAsync(Apply);
            }
            catch (Exception ex)
            {
                AppLogger.Error($"BIOS GPU MUX capability probe failed: {ex.Message}");
            }
        }

        internal void RetryGpuDiscoveryIfUnknown()
        {
            if (_disposed || _isGpuDetectionPending || ActiveGpuMuxMode >= 0 ||
                IsBiosDiscreteGpuActive || IsGpuIgpuOnlyActive ||
                Volatile.Read(ref _gpuSwitchInProgress) != 0 ||
                (_firmwareGpuMuxMode.HasValue && IsDdsUnsupported(_lastDdsStatus)) ||
                ShouldDeferBootOrActivationGpuProbe())
                return;

            _ = RefreshGpuCapabilitiesAsync(passive: true);
        }

        private bool ShouldDeferBootOrActivationGpuProbe()
        {
            if (ShouldDeferBackgroundNvidiaAccessDuringGameExit())
                return true;
            if (_exclusiveGameSession?.Phase is PreySense.Core.Games.GameSessionPhase.Activating or
                PreySense.Core.Games.GameSessionPhase.Active)
                return true;
            return false;
        }

        internal async Task RecoverBootGpuDiscoveryAsync(int[]? retryDelaysMs = null)
        {
            if (Interlocked.CompareExchange(ref _bootGpuRecoveryStarted, 1, 0) != 0)
                return;

            int[] delays = retryDelaysMs ?? [1000, 2000, 3000, 5000, 8000];
            foreach (int delayMs in delays)
            {
                if (delayMs > 0)
                    await Task.Delay(delayMs).ConfigureAwait(false);

                if (_disposed || ActiveGpuMuxMode >= 0 || IsBiosDiscreteGpuActive || IsGpuIgpuOnlyActive ||
                    Volatile.Read(ref _gpuSwitchInProgress) != 0)
                    return;

                if (_firmwareGpuMuxMode.HasValue && IsDdsUnsupported(_lastDdsStatus))
                    return;

                if (ShouldDeferBootOrActivationGpuProbe() || _isGpuDetectionPending)
                    continue;

                await RefreshGpuCapabilitiesAsync(passive: true).ConfigureAwait(false);
            }
        }

        internal void RefreshGpuPolicyOnDashboardActivation()
        {
            if (_disposed || _isGpuDetectionPending || IsBiosDiscreteGpuActive || IsGpuIgpuOnlyActive ||
                ActiveGpuMuxMode < 0 || IsDdsUnsupported(_lastDdsStatus) ||
                Volatile.Read(ref _gpuSwitchInProgress) != 0)
                return;

            // Optimus -> Automatic can change policy without changing the panel route,
            // so Windows need not emit a display-settings event. Reconcile on user
            // activation while already awake; do not add polling or wake a sleeping GPU.
            _ = RefreshGpuCapabilitiesAsync(passive: true, requireAwake: true);
        }

        public async Task RefreshGpuCapabilitiesAsync(bool passive = false, bool requireAwake = false)
        {
            if (_disposed || _isGpuDetectionPending) return;
            _isGpuDetectionPending = true;
            NotifyGpuCapabilitiesChanged();
            int revision = Volatile.Read(ref _gpuDisplayRevision);

            (bool biosDiscrete, DdsStatus? dds, bool? nvidiaDisabled)? result = null;
            try
            {
                const int attempts = 5;
                for (int attempt = 0; attempt < attempts; attempt++)
                {
                    if (_disposed || revision != Volatile.Read(ref _gpuDisplayRevision)) break;
                    result = await Task.Run(async () =>
                    {
                        using var gate = await GpuDisplayPolicyGate.EnterAsync().ConfigureAwait(false);
                        if (_disposed || revision != Volatile.Read(ref _gpuDisplayRevision) ||
                            (requireAwake && _hw.GetNvidiaDisplayPowerState() != 1) ||
                            (_hw is ProductionHardwareService && ShouldDeferBackgroundNvidiaAccessDuringGameExit()))
                            return ((bool biosDiscrete, DdsStatus? dds, bool? nvidiaDisabled)?)null;

                        // A dashboard opened immediately after a game is not a safe
                        // occasion for an opportunistic policy probe while NVIDIA still
                        // owns the panel. Let ordinary display-change reconciliation handle it.
                        if (requireAwake && _hw is ProductionHardwareService)
                        {
                            string? panelGpu = ReadInternalPanelGpu();
                            if (string.IsNullOrWhiteSpace(panelGpu) ||
                                panelGpu.Contains("NVIDIA", StringComparison.OrdinalIgnoreCase))
                                return ((bool biosDiscrete, DdsStatus? dds, bool? nvidiaDisabled)?)null;
                        }

                        var state = ReadGpuDisplayState(passive);
                        if (_isBiosMuxSupported == null)
                            ReadFirmwareDiscrete();
                        return state;
                    }).ConfigureAwait(false);

                    if (result is not { } state || state.biosDiscrete || state.nvidiaDisabled == true ||
                        HasKnownDdsSelection(state.dds) || (IsDdsUnsupported(state.dds) && _firmwareGpuMuxMode != null))
                        break;

                    if (attempt + 1 < attempts)
                        await Task.Delay(250).ConfigureAwait(false);
                }
            }
            catch (Exception ex)
            {
                AppLogger.Error($"GPU capability discovery failed: {ex.Message}");
            }

            void Apply()
            {
                _isGpuDetectionPending = false;
                if (_disposed) return;

                if (result is { } state && revision == Volatile.Read(ref _gpuDisplayRevision))
                {
                    // Invalidate older presentation reads independently of power-cap qualification.
                    if (state.biosDiscrete != IsBiosDiscreteGpuActive || state.nvidiaDisabled != NvidiaDisplayDisabled ||
                        state.dds != _lastDdsStatus)
                        Interlocked.Increment(ref _displayReadGeneration);
                    ApplyGpuDisplayState(state.biosDiscrete, state.dds, state.nvidiaDisabled);
                    NotifyGpuPowerCapAvailabilityChanged();
                }
                else
                    NotifyGpuCapabilitiesChanged();
            }
            if (_dispatcher == null || _dispatcher.CheckAccess())
                Apply();
            else if (!_dispatcher.HasShutdownStarted)
                await _dispatcher.InvokeAsync(Apply);
        }

        private DdsStatus? ReadLiveDdsStatus()
        {
            try
            {
                bool available;
                DdsStatus? status;
                if (_hw is ProductionHardwareService)
                    status = NvidiaDdsService.Instance.GetStatus(out available);
                else
                {
                    available = _hw.IsDdsAvailable;
                    status = available ? _hw.GetDdsStatus() : null;
                }
                Volatile.Write(ref _ddsInitializationMayRecover, !available &&
                    _hw is ProductionHardwareService && NvidiaDdsService.HasInstalledDisplaySwitchLibrary());
                _isDdsAvailable = available;
                return status;
            }
            catch (Exception ex)
            {
                AppLogger.Error($"GPU display status read failed: {ex.Message}");
                return null;
            }
        }

        // A firmware setting can be staged for the next boot. A known live
        // DDS selection takes precedence over it.
        private static bool HasKnownDdsSelection(DdsStatus? dds) => dds?.HasKnownSelection == true;

        private bool ReadFirmwareDiscrete()
        {
            try
            {
                int? mux = _hw.GetGpuMuxMode();
                _firmwareGpuMuxMode = mux;
                _isBiosMuxSupported = mux.HasValue;
                return mux == AcerWmi.GpuMux.Discrete;
            }
            catch (Exception ex)
            {
                AppLogger.Error($"Firmware GPU MUX read failed: {ex.Message}");
                return false;
            }
        }

        private void NotifyGpuCapabilitiesChanged()
        {
            OnPropertyChanged(nameof(GpuCapabilities));
            OnPropertyChanged(nameof(IsGpuDetectionPending));
            OnPropertyChanged(nameof(IsDdsHardwareSupported));
            OnPropertyChanged(nameof(IsBiosMuxHardwareSupported));
            OnPropertyChanged(nameof(ShowAutoTile));
            OnPropertyChanged(nameof(ShowIgpuOnlyTile));
            OnPropertyChanged(nameof(ShowDdsGpuTiles));
            OnPropertyChanged(nameof(ShowBiosDiscreteGpuTile));
            OnPropertyChanged(nameof(ShowGpuModeSection));
            OnPropertyChanged(nameof(GpuModeTileColumns));
            OnPropertyChanged(nameof(IsAutoTileEnabled));
            OnPropertyChanged(nameof(IsIgpuOnlyTileEnabled));
            OnPropertyChanged(nameof(IsOptimusTileEnabled));
            OnPropertyChanged(nameof(IsAdvancedOptimusTileEnabled));
            OnPropertyChanged(nameof(IsBiosDiscreteTileEnabled));
            OnPropertyChanged(nameof(AutoTileTooltip));
            OnPropertyChanged(nameof(IgpuOnlyTileTooltip));
            OnPropertyChanged(nameof(OptimusTileTooltip));
            OnPropertyChanged(nameof(AdvancedOptimusTileTooltip));
            OnPropertyChanged(nameof(BiosDiscreteTileTooltip));
        }

        private void NotifyGpuSelectionsChanged()
        {
            NotifyGpuCapabilitiesChanged();
            OnPropertyChanged(nameof(IsGpuEnduranceActive));
            OnPropertyChanged(nameof(IsGpuStandardActive));
            OnPropertyChanged(nameof(IsGpuUltimateActive));
            OnPropertyChanged(nameof(IsGpuOptimusActive));
            OnPropertyChanged(nameof(IsGpuAutoActive));
            OnPropertyChanged(nameof(IsGpuNvidiaOnlyActive));
            OnPropertyChanged(nameof(IsGpuAdvancedOptimusActive));
        }

        private bool IsDdsUnsupported(DdsStatus? status) =>
            _wasDdsSupported != true &&
            (status is { IsSupported: false, KmdResponse: 0 } ||
             (status == null && _isDdsAvailable == false && !Volatile.Read(ref _ddsInitializationMayRecover)));

        private void ApplyDdsStatus(DdsStatus? status)
        {
            _lastDdsStatus = status;
            if (status?.IsSupported == true)
                _wasDdsSupported = true;
            if (IsBiosDiscreteGpuActive) return;
            ActiveGpuMuxMode = status switch
            {
                { IsSupported: true, IsAutomatic: true } => 1,
                { IsSupported: true, ActiveMux: DdsActiveMux.dGPU } => 2,
                { IsSupported: true, ActiveMux: DdsActiveMux.Optimus } => 0,
                _ when _firmwareGpuMuxMode == AcerWmi.GpuMux.Automatic && IsDdsUnsupported(status) && !IsGpuIgpuOnlyActive => 1,
                _ => -1
            };
            GpuMuxModeName = IsGpuIgpuOnlyActive ? "iGPU Only" : GetGpuModeName(ActiveGpuMuxMode);
        }

        private static string GetGpuModeName(int mode) => mode switch
        {
            2 => "dGPU",
            1 => "Automatic",
            0 => "Optimus",
            _ => "—"
        };

        private static void SaveGpuModePreference(int mode)
        {
            try
            {
                PreySense.Core.Configuration.ConfigurationService.Instance.Update(cfg =>
                {
                    cfg.Session.GpuModePreference = Math.Clamp(mode, 0, 2);
                });
            }
            catch { }
        }

        [RelayCommand]
        public async Task SetGpuMuxModeAsync(object? muxParam)
        {
            if (muxParam is string mode && mode == "igpu")
            {
                await RevertInternalRefreshRatePreviewAsync();
                await ApplyIgpuOnlyAsync();
                return;
            }
            int muxVal = muxParam switch
            {
                int i => i,
                byte b => (int)b,
                string s when int.TryParse(s, out int parsed) => parsed,
                _ => -1
            };
            if (muxVal < 0 || muxVal > 2) return;

            var targetCap = muxVal switch
            {
                0 => GpuCapabilities.Optimus,
                1 => GpuCapabilities.Auto,
                2 => GpuCapabilities.AdvancedOptimus,
                _ => GpuCapabilities.Auto
            };
            if (!targetCap.IsEnabled)
            {
                DiagnosticMessage = targetCap.Reason ?? $"{GetGpuModeName(muxVal)} is unavailable.";
                return;
            }

            await RevertInternalRefreshRatePreviewAsync();

            if (IsBiosDiscreteGpuActive)
            {
                if (muxVal == 1)
                    await RestoreBiosAutomaticAsync();
                return;
            }

            await ApplyGpuMuxModeCoreAsync(muxVal, persistPreference: true);
        }

        private async Task ApplyGpuMuxModeCoreAsync(int muxVal, bool persistPreference)
        {
            if (System.Threading.Interlocked.CompareExchange(ref _gpuSwitchInProgress, 1, 0) != 0)
            {
                DiagnosticMessage = "GPU mode switch already in progress.";
                return;
            }
            int revision = System.Threading.Interlocked.Increment(ref _gpuDisplayRevision);
            DiagnosticMessage = $"Switching GPU mode to {GetGpuModeName(muxVal)}...";
            IsBusy = true;
            NotifyGpuCapabilitiesChanged();
            bool refreshTelemetryAfterSwitch = false;
            bool scheduleReconciliation = false;
            try
            {
                (refreshTelemetryAfterSwitch, scheduleReconciliation) = await ApplyGpuMuxModeLockedAsync(muxVal, persistPreference);
            }
            catch (Exception ex) { DiagnosticMessage = $"GPU mode error: {ex.Message}"; }
            finally
            {
                IsBusy = false;
                CompleteGpuSwitchAndFlushPendingDisplayRefresh();
                NotifyGpuCapabilitiesChanged();
            }

            if (refreshTelemetryAfterSwitch)
                await RefreshTelemetryAfterGpuSwitchAsync();
            else if (scheduleReconciliation)
                LastGpuReconcileTask = ReconcileRestoredNvidiaAsync(muxVal, persistPreference, revision);
        }

        private async Task<(bool RefreshTelemetry, bool ScheduleReconciliation)> ApplyGpuMuxModeLockedAsync(int muxVal, bool persistPreference)
        {
            using var policyLease = await GpuDisplayPolicyGate.EnterAsync();
            using var hardwareLease = await HardwareOperationGate.EnterDisplaySwitchAsync();
            bool restoringNvidia = IsGpuIgpuOnlyActive || await Task.Run(_hw.ReadNvidiaDisplayDisabled) == true;
            if (restoringNvidia)
            {
                if (!await Task.Run(() => _hw.SetNvidiaDisplayEnabled(true)) ||
                    !await WaitForNvidiaDisplayStateAsync(disabled: false))
                {
                    DiagnosticMessage = "Windows did not confirm re-enabling the NVIDIA GPU.";
                    return (false, false);
                }
                NvidiaDisplayDisabled = false;
                ApplyDdsStatus(null);
            }
            var current = await Task.Run(ReadLiveDdsStatus);
            if (restoringNvidia)
            {
                for (int attempt = 0; !HasKnownDdsSelection(current) && attempt < NvidiaRestorePollMaxAttempts; attempt++)
                {
                    await Task.Delay(NvidiaRestorePollDelayMs);
                    current = await Task.Run(ReadLiveDdsStatus);
                }
            }
            if (!HasKnownDdsSelection(current) && await Task.Run(ReadFirmwareDiscrete))
            {
                IsBiosDiscreteGpuActive = true;
                if (muxVal == (int)DdsDisplayMode.Automatic)
                    await RestoreBiosAutomaticAsync();
                else
                    DiagnosticMessage = "Select Auto and restart to leave firmware dGPU Only mode.";
                return (false, false);
            }
            if (!HasKnownDdsSelection(current))
            {
                if (!restoringNvidia && IsDdsUnsupported(current) &&
                    _firmwareGpuMuxMode == AcerWmi.GpuMux.Automatic && muxVal == (int)DdsDisplayMode.Automatic)
                {
                    ApplyDdsStatus(current);
                    if (persistPreference) SaveGpuModePreference(muxVal);
                    DiagnosticMessage = $"GPU mode already set to {GetGpuModeName(muxVal)}.";
                    return (false, false);
                }
                ApplyDdsStatus(current);
                if (restoringNvidia)
                {
                    DiagnosticMessage = current is { IsSupported: true, KmdResponse: not 0 }
                        ? $"NVIDIA Advanced Optimus is temporarily unavailable (driver status {current.KmdResponse}). Waiting for driver readiness..."
                        : "NVIDIA GPU was re-enabled, but Advanced Optimus is still initializing. Retrying...";
                    return (false, true);
                }
                if (current is { IsSupported: true, KmdResponse: not 0 })
                    DiagnosticMessage = $"NVIDIA Advanced Optimus is temporarily unavailable (driver status {current.KmdResponse}).";
                else
                    DiagnosticMessage = "NVIDIA Advanced Optimus is not available.";
                return (false, false);
            }
            var targetDdsMode = (DdsDisplayMode)muxVal;
            if (current!.Selects(targetDdsMode))
            {
                // Auto may currently route through either GPU. Do not reset its MUX
                // to the Optimus base or COMMIT an unchanged live driver preference.
                ApplyDdsStatus(current);
                bool refresh = false;
                if (restoringNvidia)
                {
                    await RefreshGpuAdapterAfterRestoreAsync();
                    var display = await Task.Run(() => ReadPostSwitchDisplaySnapshot());
                    ApplyPostSwitchDisplaySnapshot(display);
                    refresh = true;
                }
                if (persistPreference) SaveGpuModePreference(muxVal);
                DiagnosticMessage = $"GPU mode already set to {GetGpuModeName(muxVal)}.";
                return (refresh, false);
            }
            if (System.Windows.Application.Current is App app &&
                ReferenceEquals(_dispatcher, app.Dispatcher) &&
                !_dispatcher.HasShutdownStarted)
            {
                await _dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ContextIdle);
            }
            if (_hw is ProductionHardwareService) await Task.Run(NvmlHelper.Shutdown);
            int previousRate = await Task.Run(_hw.GetDisplayRefreshRate);
            var (ok, msg, confirmed, blocked) = await SwitchDdsAndConfirmAsync(
                targetDdsMode, GpuModeConfirmMaxAttempts, NvidiaRestorePollDelayMs);
            ApplyDdsStatus(confirmed);
            if (!ok)
            {
                if (restoringNvidia) await RefreshGpuAdapterAfterRestoreAsync();
                DiagnosticMessage = $"Could not switch GPU mode: {msg}";
                return (restoringNvidia, false);
            }
            if (confirmed?.Matches(targetDdsMode) != true)
            {
                if (restoringNvidia) await RefreshGpuAdapterAfterRestoreAsync();
                DiagnosticMessage = blocked
                    ? "GPU switch blocked by an app. Close it and try again."
                    : "GPU mode change was not confirmed.";
                return (restoringNvidia, false);
            }
            // Adapter handles acquired before re-enable may still be invalid.
            if (restoringNvidia)
                await RefreshGpuAdapterAfterRestoreAsync();
            else
                await Task.Run(() => _hw.TryRefreshGpuAdapter());
            if (persistPreference)
                SaveGpuModePreference(muxVal);
            DiagnosticMessage = $"GPU mode set to {GetGpuModeName(muxVal)}.";
            bool autoRefresh = IsAutoRefreshRateEnabled;
            bool onAc = IsAcConnected;
            var postSwitchDisplay = await Task.Run(() => ReadPostSwitchDisplaySnapshot(applyAutoOrPrevious: true, previousRate, autoRefresh, onAc));
            ApplyPostSwitchDisplaySnapshot(postSwitchDisplay);
            return (true, false);
        }

        private async Task<(bool Success, string Message, DdsStatus? Status, bool Blocked)> SwitchDdsAndConfirmAsync(
            DdsDisplayMode mode, int attempts, int delayMs)
        {
            attempts = Math.Max(1, attempts);
            if (_hw is ProductionHardwareService)
                return await Task.Run(() => NvidiaDdsService.Instance.SwitchMode(mode, attempts, delayMs)).ConfigureAwait(false);

            var result = await Task.Run(() => _hw.SetDdsMode(mode)).ConfigureAwait(false);
            DdsStatus? status = await Task.Run(_hw.GetDdsStatus).ConfigureAwait(false);
            if (!result.Success)
                return (false, result.Message, status, false);
            for (int attempt = 1; attempt < attempts && status?.Matches(mode) != true; attempt++)
            {
                await Task.Delay(delayMs).ConfigureAwait(false);
                status = await Task.Run(_hw.GetDdsStatus).ConfigureAwait(false);
            }
            return (true, result.Message, status,
                status?.Matches(mode) != true && await Task.Run(_hw.HasDdsBlockers).ConfigureAwait(false));
        }

        private async Task RefreshGpuAdapterAfterRestoreAsync()
        {
            int attempts = Math.Max(1, GpuAdapterRefreshMaxAttempts);
            for (int attempt = 0; attempt < attempts; attempt++)
            {
                if (await Task.Run(() => _hw.TryRefreshGpuAdapter()))
                    return;
                if (attempt + 1 < attempts)
                    await Task.Delay(NvidiaRestorePollDelayMs);
            }
        }

        private Task RefreshTelemetryAfterGpuSwitchAsync() => Task.Run(() =>
        {
            if (_disposed || !TelemetryCoordinator.HasActiveDemand) return;
            TelemetryCoordinator.InvalidateCurrentSnapshot(allowImmediatePoll: true);
            TelemetryCoordinator.Poll();
        });

        private async Task ReconcileRestoredNvidiaAsync(int muxVal, bool persistPreference, int revision)
        {
            try
            {
                var targetDdsMode = (DdsDisplayMode)muxVal;
                DdsStatus? readyStatus = null;
                int maxAttempts = Math.Max(1, GpuReconcileMaxAttempts);
                for (int attempt = 0; attempt < maxAttempts; attempt++)
                {
                    if (_disposed ||
                        revision != System.Threading.Volatile.Read(ref _gpuDisplayRevision) ||
                        System.Threading.Volatile.Read(ref _gpuSwitchInProgress) != 0)
                        return;

                    await Task.Delay(GpuReconcileDelayMs).ConfigureAwait(false);
                    if (_disposed ||
                        revision != System.Threading.Volatile.Read(ref _gpuDisplayRevision) ||
                        System.Threading.Volatile.Read(ref _gpuSwitchInProgress) != 0)
                        return;

                    DdsStatus? status;
                    using (await GpuDisplayPolicyGate.EnterAsync().ConfigureAwait(false))
                    {
                        if (_disposed || revision != Volatile.Read(ref _gpuDisplayRevision) ||
                            Volatile.Read(ref _gpuSwitchInProgress) != 0)
                            return;
                        status = await Task.Run(ReadLiveDdsStatus).ConfigureAwait(false);
                    }
                    if (HasKnownDdsSelection(status))
                    {
                        readyStatus = status;
                        break;
                    }
                }

                if (readyStatus == null)
                {
                    await RefreshGpuAdapterAfterRestoreAsync().ConfigureAwait(false);
                    await RefreshTelemetryAfterGpuSwitchAsync().ConfigureAwait(false);
                    await DispatchGpuUiAsync(() =>
                    {
                        if (_disposed || revision != System.Threading.Volatile.Read(ref _gpuDisplayRevision)) return;
                        DiagnosticMessage = _lastDdsStatus is { IsSupported: true, KmdResponse: not 0 }
                            ? $"NVIDIA Advanced Optimus did not become ready (driver status {_lastDdsStatus.KmdResponse})."
                            : "NVIDIA Advanced Optimus did not become ready after re-enabling the GPU.";
                    }).ConfigureAwait(false);
                    return;
                }

                bool applied = false;
                string? failureMessage = null;
                DdsStatus? finalStatus = readyStatus;
                (System.Collections.Generic.List<int> Rates, int Current, System.Collections.Generic.IReadOnlyList<DisplayTarget>? Targets, string? PanelGpu, int ExpectedSnapshotGen)? displaySnapshot = null;

                using (await GpuDisplayPolicyGate.EnterAsync().ConfigureAwait(false))
                using (await HardwareOperationGate.EnterDisplaySwitchAsync().ConfigureAwait(false))
                {
                    if (_disposed ||
                        revision != System.Threading.Volatile.Read(ref _gpuDisplayRevision) ||
                        await Task.Run(_hw.ReadNvidiaDisplayDisabled).ConfigureAwait(false) == true)
                        return;

                    int previousRate = await Task.Run(_hw.GetDisplayRefreshRate).ConfigureAwait(false);
                    if (!readyStatus.Selects(targetDdsMode))
                    {
                        if (_hw is ProductionHardwareService) await Task.Run(NvmlHelper.Shutdown).ConfigureAwait(false);
                        var (ok, msg, confirmed, blocked) = await SwitchDdsAndConfirmAsync(
                            targetDdsMode, GpuModeConfirmMaxAttempts, NvidiaRestorePollDelayMs).ConfigureAwait(false);
                        finalStatus = confirmed;
                        applied = ok && confirmed?.Matches(targetDdsMode) == true;
                        if (!ok)
                            failureMessage = $"Could not switch GPU mode: {msg}";
                        else if (!applied)
                            failureMessage = blocked
                                ? "GPU switch blocked by an app. Close it and try again."
                                : "GPU mode change was not confirmed.";
                    }
                    else
                    {
                        applied = true;
                    }

                    await RefreshGpuAdapterAfterRestoreAsync().ConfigureAwait(false);
                    if (applied)
                    {
                        try
                        {
                            bool autoRefresh = IsAutoRefreshRateEnabled;
                            bool onAc = IsAcConnected;
                            displaySnapshot = await Task.Run(() =>
                                ReadPostSwitchDisplaySnapshot(applyAutoOrPrevious: true, previousRate, autoRefresh, onAc)).ConfigureAwait(false);
                        }
                        catch { }
                    }
                }

                await DispatchGpuUiAsync(() =>
                {
                    if (_disposed || revision != System.Threading.Volatile.Read(ref _gpuDisplayRevision)) return;
                    ApplyDdsStatus(finalStatus);
                    if (applied)
                    {
                        if (persistPreference) SaveGpuModePreference(muxVal);
                        DiagnosticMessage = $"GPU mode set to {GetGpuModeName(muxVal)}.";
                        if (displaySnapshot is { } snapshot)
                            ApplyPostSwitchDisplaySnapshot(snapshot);
                    }
                    else if (failureMessage != null)
                    {
                        DiagnosticMessage = failureMessage;
                    }
                    NotifyGpuCapabilitiesChanged();
                }).ConfigureAwait(false);

                await RefreshTelemetryAfterGpuSwitchAsync().ConfigureAwait(false);
            }
            catch (Exception ex)
            {
                AppLogger.Error($"GPU restoration reconciliation failed: {ex.Message}");
            }
        }

        private async Task DispatchGpuUiAsync(Action action)
        {
            if (_dispatcher == null || _dispatcher.CheckAccess())
                action();
            else if (!_dispatcher.HasShutdownStarted)
                await _dispatcher.InvokeAsync(action);
        }

        [RelayCommand]
        public async Task SetBiosDiscreteGpuAsync()
        {
            if (IsBiosDiscreteGpuActive || IsGpuIgpuOnlyActive)
                return;
            if (!IsBiosDiscreteTileEnabled)
            {
                DiagnosticMessage = BiosDiscreteTileTooltip ?? "Hardware dGPU Only MUX is not supported on this system.";
                return;
            }

            await SetBiosGpuModeAsync(
                PreySense.Helpers.AcerWmi.GpuMux.Discrete,
                "Would you like to switch to dGPU Only mode and restart now?",
                "PreySense • Hardware Discrete GPU",
                " • Hardware Display MUX");
        }

        private async Task ApplyIgpuOnlyAsync()
        {
            if (!IsIgpuOnlyTileEnabled)
            {
                DiagnosticMessage = IgpuOnlyTileTooltip ?? "iGPU Only is unavailable.";
                return;
            }
            if (IsGpuIgpuOnlyActive ||
                System.Threading.Interlocked.CompareExchange(ref _gpuSwitchInProgress, 1, 0) != 0)
                return;

            System.Threading.Interlocked.Increment(ref _gpuDisplayRevision);
            IsBusy = true;
            NotifyGpuCapabilitiesChanged();
            try
            {
                (bool biosDiscrete, DdsStatus? dds, bool? nvidiaDisabled) current;
                GpuProcessSnapshot? processSnapshot = null;
                using (await GpuDisplayPolicyGate.EnterAsync())
                using (await HardwareOperationGate.EnterDisplaySwitchAsync())
                {
                    current = await Task.Run(() => ReadGpuDisplayState(passive: false));
                    if (GetIgpuSwitchBlockReason(current) is { } reason)
                    {
                        ApplyGpuDisplayState(current.biosDiscrete, current.dds, current.nvidiaDisabled);
                        DiagnosticMessage = reason;
                        return;
                    }
                    if (_hw is ProductionHardwareService || GpuChangeRequestConfirmer is not null)
                    {
                        processSnapshot = await Task.Run(DetectActiveNvidiaGpuProcesses);
                    }
                }

                if (processSnapshot is not null)
                {
                    var request = BuildGpuChangeConfirmationRequest(
                        LocalizeOrFallback("GpuMode_IgpuOnly_ConfirmMessage",
                            "Switching to iGPU Only disables the NVIDIA GPU to reduce power consumption.\n\nYou can re-enable it at any time by selecting Auto. No restart is required."),
                        LocalizationService.WindowTitle("GpuMode_IgpuOnly_ConfirmTitle"),
                        LocalizationService.WindowSubtitle("GpuMode_IgpuOnly_ConfirmTitle"),
                        LocalizeOrFallback("Switch", "Switch"),
                        processSnapshot);
                    if (!ConfirmGpuChange(request))
                        return;
                }

                using var policyLease = await GpuDisplayPolicyGate.EnterAsync();
                using var hardwareLease = await HardwareOperationGate.EnterDisplaySwitchAsync();

                current = await Task.Run(() => ReadGpuDisplayState(passive: false));
                if (GetIgpuSwitchBlockReason(current) is { } validationFailure)
                {
                    ApplyGpuDisplayState(current.biosDiscrete, current.dds, current.nvidiaDisabled);
                    DiagnosticMessage = validationFailure;
                    return;
                }

                if (System.Windows.Application.Current is App app &&
                    ReferenceEquals(_dispatcher, app.Dispatcher) &&
                    !_dispatcher.HasShutdownStarted)
                {
                    await _dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ContextIdle);
                }
                if (current.dds?.Selects(DdsDisplayMode.Optimus) != true)
                {
                    var (success, message, confirmed, _) = await SwitchDdsAndConfirmAsync(DdsDisplayMode.Optimus, 20, 250);
                    if (!success)
                    {
                        DiagnosticMessage = $"Could not route the display through Optimus: {message}";
                        return;
                    }
                    ApplyDdsStatus(confirmed);
                    if (confirmed?.Matches(DdsDisplayMode.Optimus) != true)
                    {
                        DiagnosticMessage = "Optimus routing was not confirmed. The NVIDIA GPU remains enabled.";
                        return;
                    }
                }
                if (_hw is ProductionHardwareService && !await Task.Run(DisplayManager.CanDisableNvidiaDisplayAdapter))
                {
                    DiagnosticMessage = "Windows has not confirmed that the display can run without NVIDIA. Disconnect displays driven by NVIDIA and try again.";
                    return;
                }
                if (_hw is ProductionHardwareService)
                    await Task.Run(ReleaseNativeGpuResources);
                if (!await Task.Run(() => _hw.SetNvidiaDisplayEnabled(false)) ||
                    !await WaitForNvidiaDisplayStateAsync(disabled: true))
                {
                    DiagnosticMessage = "Windows did not confirm disabling the NVIDIA GPU.";
                    return;
                }
                ApplyGpuDisplayState(false, null, true);
                DiagnosticMessage = "GPU mode set to iGPU Only.";
                var display = await Task.Run(() => ReadPostSwitchDisplaySnapshot());
                if (!_disposed)
                    ApplyPostSwitchDisplaySnapshot(display);
            }
            catch (Exception ex) { DiagnosticMessage = $"GPU mode error: {ex.Message}"; }
            finally
            {
                if (_hw is ProductionHardwareService)
                {
                    try { NvidiaDdsService.Instance.Dispose(); }
                    catch { }
                }
                IsBusy = false;
                CompleteGpuSwitchAndFlushPendingDisplayRefresh();
                NotifyGpuCapabilitiesChanged();
            }
        }

        private void CompleteGpuSwitchAndFlushPendingDisplayRefresh()
        {
            lock (_displaySettingsDebounceLock ?? this)
            {
                System.Threading.Volatile.Write(ref _gpuSwitchInProgress, 0);
                if (!_pendingDisplayRefreshAfterSwitch)
                    return;
                _pendingDisplayRefreshAfterSwitch = false;
                if (!_disposed)
                    TriggerDisplayStateRefresh(150);
            }
        }

        private string? GetIgpuSwitchBlockReason((bool biosDiscrete, DdsStatus? dds, bool? nvidiaDisabled) state)
        {
            if (state.biosDiscrete) return "Switch out of firmware dGPU Only before selecting iGPU Only.";
            if (state.nvidiaDisabled == true) return "iGPU Only is already active.";
            if (!state.nvidiaDisabled.HasValue)
                return Volatile.Read(ref _nvidiaAdapterPresent)
                    ? "Windows detected NVIDIA but could not confirm its device state."
                    : "Windows did not confirm a single NVIDIA display adapter.";
            if (state.dds is { IsSupported: true, KmdResponse: not 0 } failed)
                return $"NVIDIA Advanced Optimus is temporarily unavailable (driver status {failed.KmdResponse}).";
            if (state.dds is { IsSupported: false }) return "The NVIDIA driver does not report Advanced Optimus support.";
            return HasKnownDdsSelection(state.dds) ? null : "NVIDIA Advanced Optimus display routing could not be verified.";
        }

        private void ReleaseNativeGpuResources()
        {
            if (_hw is not ProductionHardwareService prod) return;
            // The caller holds the hardware gate while NVIDIA sessions are released.
            try { prod.ReleaseGpuResources(); }
            finally { NvidiaDdsService.Instance.Dispose(); }
        }

        private async Task<bool> WaitForNvidiaDisplayStateAsync(bool disabled)
        {
            for (int attempt = 0; attempt < 12; attempt++)
            {
                if (await Task.Run(_hw.ReadNvidiaDisplayDisabled) == disabled) return true;
                await Task.Delay(250);
            }
            return false;
        }

        private Task RestoreBiosAutomaticAsync() => SetBiosGpuModeAsync(
            AcerWmi.GpuMux.Automatic, "Would you like to switch to Auto and restart now?",
            "PreySense • Auto", " • Auto");

        private async Task SetBiosGpuModeAsync(int muxMode, string message, string title, string subtitle)
        {
            var processSnapshot = (_hw is ProductionHardwareService || GpuProcessDetector is not null)
                ? await Task.Run(DetectActiveNvidiaGpuProcesses)
                : new GpuProcessSnapshot(IsAvailable: true, Applications: Array.Empty<string>());
            var request = BuildGpuChangeConfirmationRequest(
                message,
                title,
                subtitle,
                LocalizeOrFallback("Apply_And_Restart_Now", "Apply & Restart Now"),
                processSnapshot);
            if (!ConfirmGpuChange(request))
                return;

            IsBusy = true;
            try
            {
                bool ok = await Task.Run(() => _hw.SetGpuMuxMode(muxMode));
                if (ok)
                {
                    IsBiosDiscreteGpuActive = muxMode == PreySense.Helpers.AcerWmi.GpuMux.Discrete;
                    NotifyGpuSelectionsChanged();
                    DiagnosticMessage = "Restarting to apply the GPU mode...";
                    RestartToApplyGpuMode();
                }
                else
                {
                    DiagnosticMessage = "Could not set the GPU mode.";
                }
            }
            catch (Exception ex)
            {
                DiagnosticMessage = $"GPU mode error: {ex.Message}";
            }
            finally
            {
                IsBusy = false;
            }
        }

        internal sealed record GpuProcessCandidate(
            int ProcessId,
            int SessionId,
            string ProcessName,
            string? FileDescription,
            string? ProductName,
            string? ExecutablePathOrName);

        internal sealed record GpuProcessSnapshot(bool IsAvailable, IReadOnlyList<string> Applications);

        internal sealed record GpuChangeConfirmationRequest(
            string Title,
            string Subtitle,
            string Message,
            string ConfirmText,
            string WarningTitle,
            string WarningMessage,
            IReadOnlyList<string> WarningItems,
            bool IsProcessDetectionAvailable);

        private static readonly HashSet<string> _ignoredGpuSystemProcessNames = new(StringComparer.OrdinalIgnoreCase)
        {
            "dwm", "csrss", "winlogon", "services", "lsass", "smss", "wininit",
            "svchost", "fontdrvhost", "igfxem", "igfxhk", "igfxext",
            "nvcontainer", "nvdisplay.container", "nvsettings", "nvspcaps64",
            "nvsphelper64", "nvwmi64", "nvcplui", "atieclxx", "atiesrxx",
            "explorer", "taskhostw", "sihost", "runtimebroker", "shellexperiencehost",
            "searchhost", "startmenuexperiencehost", "textinputhost",
            "applicationframehost", "systemsettings", "dllhost", "conhost",
            "audiodg", "ctfloader", "spoolsv", "wlanext", "msdtc",
        };

        internal Func<bool>? GpuChangeConfirmer { get; set; }
        internal Func<GpuChangeConfirmationRequest, bool>? GpuChangeRequestConfirmer { get; set; }
        internal Func<GpuProcessSnapshot>? GpuProcessDetector { get; set; }

        private static string LocalizeOrFallback(string key, string fallback)
        {
            string value = LocalizationService.Get(key);
            return string.IsNullOrEmpty(value) || string.Equals(value, key, StringComparison.Ordinal)
                ? fallback
                : value;
        }

        internal static string ResolveFriendlyApplicationName(
            string? fileDescription,
            string? productName,
            string? executablePathOrName)
        {
            if (!string.IsNullOrWhiteSpace(fileDescription))
                return fileDescription.Trim();

            if (!string.IsNullOrWhiteSpace(productName))
                return productName.Trim();

            if (!string.IsNullOrWhiteSpace(executablePathOrName))
            {
                string trimmed = executablePathOrName.Trim();
                string fileName = Path.GetFileNameWithoutExtension(trimmed);
                if (!string.IsNullOrWhiteSpace(fileName))
                    return fileName;
                return trimmed;
            }

            return string.Empty;
        }

        internal static GpuProcessSnapshot DetectActiveNvidiaGpuProcessesCore(
            Func<int?> readDisplayPowerState,
            Func<IReadOnlyList<GpuProcessCandidate>?> queryActiveProcesses,
            int? currentProcessId = null)
        {
            int? powerState;
            try
            {
                powerState = readDisplayPowerState();
            }
            catch
            {
                return new GpuProcessSnapshot(IsAvailable: false, Applications: Array.Empty<string>());
            }

            if (powerState is null)
                return new GpuProcessSnapshot(IsAvailable: false, Applications: Array.Empty<string>());

            // Skip NVAPI queries when the dGPU is asleep (not in D0) so we never wake it.
            if (powerState != 1)
                return new GpuProcessSnapshot(IsAvailable: true, Applications: Array.Empty<string>());

            IReadOnlyList<GpuProcessCandidate>? candidates;
            try
            {
                candidates = queryActiveProcesses();
            }
            catch
            {
                return new GpuProcessSnapshot(IsAvailable: false, Applications: Array.Empty<string>());
            }

            if (candidates is null)
                return new GpuProcessSnapshot(IsAvailable: false, Applications: Array.Empty<string>());

            int selfPid = currentProcessId ?? Environment.ProcessId;
            var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var apps = new List<string>();

            foreach (var candidate in candidates)
            {
                if (candidate.ProcessId == selfPid || candidate.SessionId == 0)
                    continue;

                if (string.IsNullOrWhiteSpace(candidate.ProcessName) ||
                    _ignoredGpuSystemProcessNames.Contains(candidate.ProcessName))
                    continue;

                string friendlyName = ResolveFriendlyApplicationName(
                    candidate.FileDescription,
                    candidate.ProductName,
                    candidate.ExecutablePathOrName ?? candidate.ProcessName);

                if (!string.IsNullOrWhiteSpace(friendlyName) && seen.Add(friendlyName))
                    apps.Add(friendlyName);
            }

            return new GpuProcessSnapshot(IsAvailable: true, Applications: apps);
        }

        private GpuProcessSnapshot DetectActiveNvidiaGpuProcesses()
        {
            if (GpuProcessDetector is not null)
                return GpuProcessDetector();

            if (_hw is not ProductionHardwareService)
                return new GpuProcessSnapshot(IsAvailable: true, Applications: Array.Empty<string>());

            return DetectActiveNvidiaGpuProcessesCore(
                readDisplayPowerState: () => DeviceHelper.GetDisplayDevicePowerState("VEN_10DE"),
                queryActiveProcesses: QueryNvidiaActiveApplications);
        }

        private static IReadOnlyList<GpuProcessCandidate>? QueryNvidiaActiveApplications()
        {
            try
            {
                var gpu = NvAPIWrapper.GPU.PhysicalGPU
                    .GetPhysicalGPUs()
                    .FirstOrDefault(g =>
                        g.FullName.Contains("NVIDIA", StringComparison.OrdinalIgnoreCase) &&
                        g.SystemType != NvAPIWrapper.Native.GPU.SystemType.Unknown);
                if (gpu is null)
                    return null;

                Process[] processes = gpu.GetActiveApplications();
                var results = new List<GpuProcessCandidate>(processes.Length);
                foreach (Process process in processes)
                {
                    try
                    {
                        int pid = process.Id;
                        int sessionId = process.SessionId;
                        string processName = process.ProcessName;
                        string? fileDescription = null;
                        string? productName = null;
                        string? fileName = null;
                        try
                        {
                            var module = process.MainModule;
                            if (module is not null)
                            {
                                fileName = module.FileName;
                                var versionInfo = module.FileVersionInfo;
                                fileDescription = versionInfo.FileDescription;
                                productName = versionInfo.ProductName;
                            }
                        }
                        catch
                        {
                            // Protected/elevated processes may deny MainModule access; ProcessName still applies.
                        }

                        results.Add(new GpuProcessCandidate(
                            pid,
                            sessionId,
                            processName,
                            fileDescription,
                            productName,
                            fileName ?? processName));
                    }
                    catch
                    {
                        // Process may have exited during enumeration.
                    }
                    finally
                    {
                        process.Dispose();
                    }
                }

                return results;
            }
            catch (Exception ex)
            {
                AppLogger.Debug(() => $"GPU active process detection unavailable: {ex.Message}");
                return null;
            }
        }

        internal static GpuChangeConfirmationRequest BuildGpuChangeConfirmationRequest(
            string baseMessage,
            string title,
            string subtitle,
            string confirmText,
            GpuProcessSnapshot processSnapshot)
        {
            if (processSnapshot.IsAvailable && processSnapshot.Applications.Count > 0)
            {
                string warningTitle = LocalizeOrFallback(
                    "GpuMode_ActiveAppsWarningTitle",
                    "Active NVIDIA GPU Applications");
                string warningMessage = LocalizeOrFallback(
                    "GpuMode_ActiveAppsWarningNotice",
                    "The following applications may be interrupted:");
                return new GpuChangeConfirmationRequest(
                    Title: title,
                    Subtitle: subtitle,
                    Message: baseMessage,
                    ConfirmText: confirmText,
                    WarningTitle: warningTitle,
                    WarningMessage: warningMessage,
                    WarningItems: processSnapshot.Applications,
                    IsProcessDetectionAvailable: true);
            }

            return new GpuChangeConfirmationRequest(
                Title: title,
                Subtitle: subtitle,
                Message: baseMessage,
                ConfirmText: confirmText,
                WarningTitle: string.Empty,
                WarningMessage: string.Empty,
                WarningItems: Array.Empty<string>(),
                IsProcessDetectionAvailable: processSnapshot.IsAvailable);
        }

        private bool ConfirmGpuChange(GpuChangeConfirmationRequest request)
        {
            if (GpuChangeRequestConfirmer is not null)
                return GpuChangeRequestConfirmer(request);

            if (GpuChangeConfirmer is not null)
                return GpuChangeConfirmer();

            if (System.Windows.Application.Current is not App app || app.Dispatcher == null)
                return false;

            bool? dialogResult = false;
            void Show()
            {
                var owner = app.Windows.OfType<Window>()
                    .FirstOrDefault(w => w.IsActive)
                    ?? app.MainWindow;
                var dialog = new Views.CustomModalDialog
                {
                    Owner = owner,
                    Title = request.Title,
                    HeaderSubtitle = request.Subtitle,
                    Message = request.Message,
                    ConfirmText = request.ConfirmText,
                    WarningTitle = request.WarningTitle,
                    WarningMessage = request.WarningMessage,
                    WarningItems = request.WarningItems
                };
                dialogResult = dialog.ShowDialog();
            }

            if (app.Dispatcher.CheckAccess())
                Show();
            else
                app.Dispatcher.Invoke(Show);

            return dialogResult == true;
        }

        private static void RestartToApplyGpuMode()
        {
            // /t 0 and no comment. A delayed shutdown with /c opens a second Windows dialog.
            System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo
            {
                FileName = "shutdown.exe",
                Arguments = "/r /t 0 /f",
                CreateNoWindow = true,
                UseShellExecute = false
            });
        }


    }
}
