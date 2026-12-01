using System;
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

        // GPU Power Target & Driver Hardware Controls
        [ObservableProperty] private int? _gpuBasePowerWatts;



        [ObservableProperty] private string _gpuStateDescription = "—";
        [ObservableProperty] private string _activeGpuPowerCeiling = "—";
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
        [NotifyPropertyChangedFor(nameof(ShowDdsGpuTiles))]
        [NotifyPropertyChangedFor(nameof(ShowIgpuOnlyTile))]
        private bool _isBiosDiscreteGpuActive;

        [ObservableProperty]
        [NotifyPropertyChangedFor(nameof(ShowIgpuOnlyTile))]
        [NotifyPropertyChangedFor(nameof(ShowDdsGpuTiles))]
        [NotifyPropertyChangedFor(nameof(ShowBiosDiscreteGpuTile))]
        [NotifyPropertyChangedFor(nameof(IsGpuIgpuOnlyActive))]
        [NotifyPropertyChangedFor(nameof(GpuModeTileColumns))]
        private bool? _nvidiaDisplayDisabled;

        public bool IsGpuIgpuOnlyActive => NvidiaDisplayDisabled == true;
        public bool ShowIgpuOnlyTile => !IsBiosDiscreteGpuActive && NvidiaDisplayDisabled.HasValue;
        public bool ShowDdsGpuTiles => !IsBiosDiscreteGpuActive && !IsGpuIgpuOnlyActive;
        public bool ShowBiosDiscreteGpuTile => !IsGpuIgpuOnlyActive;
        public int GpuModeTileColumns => 1 + (ShowIgpuOnlyTile ? 1 : 0) + (ShowDdsGpuTiles ? 2 : 0)
            + (ShowBiosDiscreteGpuTile ? 1 : 0);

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

        private (bool biosDiscrete, DdsStatus? dds, bool? nvidiaDisabled) ReadGpuDisplayState()
        {
            try
            {
                if (_hw.IsBiosDiscreteGpuActive) return (true, null, null);
            }
            catch (Exception ex) { AppLogger.Error($"GPU topology read failed: {ex.Message}"); }

            bool? disabled = _hw.ReadNvidiaDisplayDisabled();
            if (disabled == true) return (false, null, true);
            DdsStatus? dds = ReadLiveDdsStatus();
            return (!HasKnownDdsSelection(dds) && ReadFirmwareDiscrete(), dds, HasKnownDdsSelection(dds) ? disabled : null);
        }

        private void ApplyGpuDisplayState(bool biosDiscrete, DdsStatus? dds, bool? nvidiaDisabled)
        {
            IsBiosDiscreteGpuActive = biosDiscrete;
            NvidiaDisplayDisabled = nvidiaDisabled;
            ApplyDdsStatus(dds);
        }

        private DdsStatus? ReadLiveDdsStatus()
        {
            try { return _hw.IsDdsAvailable ? _hw.GetDdsStatus() : null; }
            catch (Exception ex)
            {
                AppLogger.Error($"GPU display status read failed: {ex.Message}");
                return null;
            }
        }

        // A firmware setting can be staged for the next boot. A known live
        // DDS selection takes precedence over it.
        private static bool HasKnownDdsSelection(DdsStatus? dds) => dds is
            { IsSupported: true, KmdResponse: 0, IsAutomatic: true } or
            { IsSupported: true, KmdResponse: 0, ActiveMux: DdsActiveMux.Optimus or DdsActiveMux.dGPU };

        private bool ReadFirmwareDiscrete()
        {
            try { return _hw.GetGpuMuxMode() == AcerWmi.GpuMux.Discrete; }
            catch (Exception ex)
            {
                AppLogger.Error($"Firmware GPU MUX read failed: {ex.Message}");
                return false;
            }
        }

        private void NotifyGpuSelectionsChanged()
        {
            OnPropertyChanged(nameof(ShowDdsGpuTiles));
            OnPropertyChanged(nameof(GpuModeTileColumns));
            OnPropertyChanged(nameof(IsGpuEnduranceActive));
            OnPropertyChanged(nameof(IsGpuStandardActive));
            OnPropertyChanged(nameof(IsGpuUltimateActive));
            OnPropertyChanged(nameof(IsGpuOptimusActive));
            OnPropertyChanged(nameof(IsGpuAutoActive));
            OnPropertyChanged(nameof(IsGpuNvidiaOnlyActive));
            OnPropertyChanged(nameof(IsGpuAdvancedOptimusActive));
        }

        private void ApplyDdsStatus(DdsStatus? status)
        {
            if (IsBiosDiscreteGpuActive) return;
            ActiveGpuMuxMode = status switch
            {
                { IsSupported: true, KmdResponse: 0, IsAutomatic: true } => 1,
                { IsSupported: true, KmdResponse: 0, ActiveMux: DdsActiveMux.dGPU } => 2,
                { IsSupported: true, KmdResponse: 0, ActiveMux: DdsActiveMux.Optimus } => 0,
                _ => -1
            };
            GpuMuxModeName = IsGpuIgpuOnlyActive ? "iGPU Only" : GetGpuModeName(ActiveGpuMuxMode);
        }

        private static string GetGpuModeName(int mode) => mode switch
        {
            2 => "NVIDIA GPU Only",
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
            System.Threading.Interlocked.Increment(ref _gpuDisplayRevision);
            DiagnosticMessage = $"Switching GPU mode to {GetGpuModeName(muxVal)}...";
            IsBusy = true;
            try
            {
                using var hardwareLease = await HardwareOperationGate.EnterDisplaySwitchAsync();
                bool restoringNvidia = IsGpuIgpuOnlyActive || await Task.Run(_hw.ReadNvidiaDisplayDisabled) == true;
                if (restoringNvidia)
                {
                    if (!await Task.Run(() => _hw.SetNvidiaDisplayEnabled(true)) ||
                        !await WaitForNvidiaDisplayStateAsync(disabled: false))
                    {
                        DiagnosticMessage = "Windows did not confirm re-enabling the NVIDIA GPU.";
                        return;
                    }
                    NvidiaDisplayDisabled = false;
                    ApplyDdsStatus(null);
                }
                var current = await Task.Run(ReadLiveDdsStatus);
                for (int attempt = 0; restoringNvidia && !HasKnownDdsSelection(current) && attempt < 12; attempt++)
                {
                    await Task.Delay(250);
                    current = await Task.Run(ReadLiveDdsStatus);
                }
                if (!HasKnownDdsSelection(current) && await Task.Run(ReadFirmwareDiscrete))
                {
                    IsBiosDiscreteGpuActive = true;
                    if (muxVal == (int)DdsDisplayMode.Automatic)
                        await RestoreBiosAutomaticAsync();
                    else
                        DiagnosticMessage = "Select Auto and restart to leave firmware dGPU Only mode.";
                    return;
                }
                if (current?.IsSupported != true)
                {
                    DiagnosticMessage = "NVIDIA Advanced Optimus is not available.";
                    return;
                }
                var targetDdsMode = (DdsDisplayMode)muxVal;
                if (current.Matches(targetDdsMode))
                {
                    // Auto may currently route through either GPU. Do not reset its MUX
                    // to the Optimus base or COMMIT an unchanged live driver preference.
                    ApplyDdsStatus(current);
                    if (restoringNvidia) await Task.Run(_hw.RefreshGpuAdapter);
                    if (persistPreference) SaveGpuModePreference(muxVal);
                    DiagnosticMessage = $"GPU mode already set to {GetGpuModeName(muxVal)}.";
                    return;
                }
                var prevRenderMode = System.Windows.Media.RenderOptions.ProcessRenderMode;
                try
                {
                    System.Windows.Media.RenderOptions.ProcessRenderMode = System.Windows.Interop.RenderMode.SoftwareOnly;
                    if (System.Windows.Application.Current is App app &&
                        ReferenceEquals(_dispatcher, app.Dispatcher) &&
                        !_dispatcher.HasShutdownStarted)
                    {
                        await _dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ContextIdle);
                    }
                    if (_hw is ProductionHardwareService) await Task.Run(NvmlHelper.Shutdown);
                    var (ok, msg) = await Task.Run(() => _hw.SetDdsMode(targetDdsMode));
                    if (!ok)
                    {
                        ApplyDdsStatus(await Task.Run(() => _hw.GetDdsStatus()));
                        DiagnosticMessage = $"Could not switch GPU mode: {msg}";
                        return;
                    }
                    DdsStatus? confirmed = null;
                    for (int attempt = 0; attempt < 20; attempt++)
                    {
                        confirmed = await Task.Run(() => _hw.GetDdsStatus());
                        if (confirmed?.Matches(targetDdsMode) == true) break;
                        if (attempt < 19) await Task.Delay(250);
                    }
                    ApplyDdsStatus(confirmed);
                    if (confirmed?.Matches(targetDdsMode) != true)
                    {
                        bool blocked = await Task.Run(() => _hw.HasDdsBlockers());
                        DiagnosticMessage = blocked
                            ? "GPU switch blocked by an app. Close it and try again."
                            : "GPU mode change was not confirmed.";
                        return;
                    }
                    // Adapter handles acquired before re-enable may still be invalid.
                    await Task.Run(_hw.RefreshGpuAdapter);
                    if (persistPreference)
                        SaveGpuModePreference(muxVal);
                    DiagnosticMessage = $"GPU mode set to {GetGpuModeName(muxVal)}.";
                    var display = await Task.Run(() => (_hw.GetSupportedRefreshRates(), _hw.GetDisplayRefreshRate()));
                    ApplyRefreshRateOptions(display.Item1, display.Item2);
                }
                finally { System.Windows.Media.RenderOptions.ProcessRenderMode = prevRenderMode; }
            }
            catch (Exception ex) { DiagnosticMessage = $"GPU mode error: {ex.Message}"; }
            finally
            {
                IsBusy = false;
                System.Threading.Volatile.Write(ref _gpuSwitchInProgress, 0);
            }
        }

        [RelayCommand]
        public async Task SetBiosDiscreteGpuAsync()
        {
            if (IsBiosDiscreteGpuActive || IsGpuIgpuOnlyActive)
                return;

            await SetBiosGpuModeAsync(
                PreySense.Helpers.AcerWmi.GpuMux.Discrete,
                "Would you like to switch to dGPU Only mode and restart now?",
                "PreySense • Hardware Discrete GPU",
                " • Hardware Display MUX");
        }

        private async Task ApplyIgpuOnlyAsync()
        {
            if (!ShowIgpuOnlyTile || IsGpuIgpuOnlyActive ||
                System.Threading.Interlocked.CompareExchange(ref _gpuSwitchInProgress, 1, 0) != 0)
                return;

            System.Threading.Interlocked.Increment(ref _gpuDisplayRevision);
            IsBusy = true;
            var previousRenderMode = System.Windows.Media.RenderOptions.ProcessRenderMode;
            try
            {
                using var hardwareLease = await HardwareOperationGate.EnterDisplaySwitchAsync();
                var current = await Task.Run(ReadGpuDisplayState);
                if (current.biosDiscrete || current.nvidiaDisabled != false || !HasKnownDdsSelection(current.dds))
                {
                    DiagnosticMessage = "iGPU Only requires a working NVIDIA Advanced Optimus connection.";
                    return;
                }
                if (await Task.Run(_hw.HasDdsBlockers))
                {
                    DiagnosticMessage = "Close apps blocking the GPU switch, then try again.";
                    return;
                }
                if (_hw is ProductionHardwareService && !ConfirmGpuChange(
                    "Switching to iGPU Only disables the NVIDIA GPU in Windows. Displays connected to it may disconnect. Select Auto to re-enable it.",
                    "PreySense • iGPU Only", " • iGPU Only", "Switch"))
                    return;

                System.Windows.Media.RenderOptions.ProcessRenderMode = System.Windows.Interop.RenderMode.SoftwareOnly;
                if (System.Windows.Application.Current is App app &&
                    ReferenceEquals(_dispatcher, app.Dispatcher) &&
                    !_dispatcher.HasShutdownStarted)
                {
                    await _dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ContextIdle);
                }
                if (_hw is ProductionHardwareService) await Task.Run(NvmlHelper.Shutdown);
                if (current.dds?.Matches(DdsDisplayMode.Optimus) != true)
                {
                    var (success, message) = await Task.Run(() => _hw.SetDdsMode(DdsDisplayMode.Optimus));
                    if (!success)
                    {
                        DiagnosticMessage = $"Could not route the display through Optimus: {message}";
                        return;
                    }
                    DdsStatus? confirmed = null;
                    for (int attempt = 0; attempt < 20; attempt++)
                    {
                        confirmed = await Task.Run(ReadLiveDdsStatus);
                        if (confirmed?.Matches(DdsDisplayMode.Optimus) == true) break;
                        await Task.Delay(250);
                    }
                    ApplyDdsStatus(confirmed);
                    if (confirmed?.Matches(DdsDisplayMode.Optimus) != true)
                    {
                        DiagnosticMessage = "Optimus routing was not confirmed. The NVIDIA GPU remains enabled.";
                        return;
                    }
                }
                if (!await Task.Run(() => _hw.SetNvidiaDisplayEnabled(false)) ||
                    !await WaitForNvidiaDisplayStateAsync(disabled: true))
                {
                    DiagnosticMessage = "Windows did not confirm disabling the NVIDIA GPU.";
                    return;
                }
                ApplyGpuDisplayState(false, null, true);
                DiagnosticMessage = "GPU mode set to iGPU Only.";
            }
            catch (Exception ex) { DiagnosticMessage = $"GPU mode error: {ex.Message}"; }
            finally
            {
                System.Windows.Media.RenderOptions.ProcessRenderMode = previousRenderMode;
                IsBusy = false;
                System.Threading.Volatile.Write(ref _gpuSwitchInProgress, 0);
            }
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
            if (!ConfirmGpuChange(message, title, subtitle))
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

        internal Func<bool>? GpuChangeConfirmer { get; set; }

        private bool ConfirmGpuChange(string message, string title, string subtitle, string confirmText = "Apply & Restart Now")
        {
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
                    Title = title,
                    HeaderSubtitle = subtitle,
                    Message = message,
                    ConfirmText = confirmText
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
