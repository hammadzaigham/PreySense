using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Windows;
using System.Windows.Media;
using PreySense.Core.Configuration;
using PreySense.Core.Driver;
using PreySense.Frontend.Controls;
using PreySense.Frontend.ViewModels;
using PreySense.Helpers;

namespace PreySense.Frontend.Views
{
    public partial class ModeSettingsWindow : Window
    {
        private int _selectedModeIndex = 2; // 0=Eco, 1=Quiet, 2=Balanced, 3=Perf, 4=Turbo
        private bool _isUpdatingUi;
        private readonly Dictionary<int, ModeTuningConfig> _drafts = new();
        private ModeTuningConfig Draft => _drafts[_selectedModeIndex];
        private readonly System.Windows.Threading.DispatcherTimer _verificationTimer = new()
        {
            Interval = TimeSpan.FromSeconds(3)
        };

        public ModeSettingsWindow()
        {
            InitializeComponent();

            SliderTau.PreviewMouseLeftButtonUp += (_, _) => CommitSlider(SliderTau);
            _verificationTimer.Tick += (_, _) =>
            {
                _verificationTimer.Stop();
                SetVerificationText(string.Empty);
            };
            Loaded += ModeSettingsWindow_Loaded;
            foreach (string name in MainViewModel.CpuBoostModeNames)
                DropdownCpuBoost.Items.Add(name);
            DropdownCpuBoost.SelectionChanged += CpuBoostDropdown_Changed;
            Closed += (_, _) =>
            {
                _verificationTimer.Stop();
                if (DataContext is MainViewModel vm)
                    vm.PropertyChanged -= OnTuningVmPropertyChanged;
                DropdownCpuBoost.SelectionChanged -= CpuBoostDropdown_Changed;
            };
        }

        private void SetVerificationText(string text, Brush? foreground = null)
        {
            bool hasText = !string.IsNullOrWhiteSpace(text);
            TuningVerificationText.Text = hasText ? text : string.Empty;
            if (foreground is not null)
                TuningVerificationText.Foreground = foreground;
            TuningVerificationText.Visibility = hasText ? Visibility.Visible : Visibility.Collapsed;
            TuningVerificationText.Margin = hasText ? new Thickness(14, 8, 14, 4) : new Thickness(14, 0, 14, 0);
        }

        private async void ModeSettingsWindow_Loaded(object sender, RoutedEventArgs e)
        {
            try
            {
                SyncFromViewModel();
                if (DataContext is MainViewModel vm)
                {
                    vm.PropertyChanged -= OnTuningVmPropertyChanged;
                    vm.PropertyChanged += OnTuningVmPropertyChanged;
                    await vm.RefreshGpuPowerCapAsync();
                    await vm.RefreshAdapterPowerLimitAsync();
                    if (IsLoaded)
                    {
                        UpdateApplyLimitPanels();
                        UpdateActionButtonsEnabled();
                    }
                }
            }
            catch (Exception ex)
            {
                AppLogger.Error($"ModeSettingsWindow_Loaded: {ex}");
            }
        }

        private void AdapterPowerLimit_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
        {
            if (DataContext is MainViewModel vm)
                vm.PreviewAdapterPowerLimitPresetIndex((int)Math.Round(e.NewValue));
        }

        private async void AdapterPowerLimit_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
        {
            if (!IsLoaded || DataContext is not MainViewModel vm) return;
            await vm.SetAdapterPowerLimitPresetIndexAsync((int)Math.Round(e.NewValue));
        }

        private void OnTuningVmPropertyChanged(object? sender, PropertyChangedEventArgs e)
        {
            if (e.PropertyName == nameof(MainViewModel.ActivePowerMode) && IsLoaded && sender is MainViewModel activeVm)
            {
                if (ModeByteToIndex(activeVm.ActivePowerMode) != _selectedModeIndex)
                    SyncFromViewModel();
            }
            else if (e.PropertyName is nameof(MainViewModel.SupportedPowerModes)
                or nameof(MainViewModel.AvailablePowerModes)
                or nameof(MainViewModel.IsAcConnected)
                or nameof(MainViewModel.IsEcoAvailable)
                or nameof(MainViewModel.IsQuietAvailable)
                or nameof(MainViewModel.IsBalancedAvailable)
                or nameof(MainViewModel.IsPerformanceAvailable)
                or nameof(MainViewModel.IsTurboAvailable) && IsLoaded)
            {
                PopulateModeCombo();
                LoadModeData();
                if (sender is MainViewModel modeVm)
                {
                    LoadGpuPowerRows(modeVm);
                    UpdateApplyLimitPanels();
                    UpdateActionButtonsEnabled();
                }
            }
            else if (e.PropertyName == nameof(MainViewModel.IsHardwareTuningEnabled) && IsLoaded)
                LoadModeData();
            else if ((e.PropertyName is nameof(MainViewModel.GpuBasePowerWatts)
                or nameof(MainViewModel.GpuPowerCapState)
                or nameof(MainViewModel.IsModeGpuPowerTuningAvailable)
                or nameof(MainViewModel.IsGpuPowerLimitDetecting)
                or nameof(MainViewModel.IsGpuPowerLimitAvailable)
                or nameof(MainViewModel.IsGpuPowerLimitSupported)
                or nameof(MainViewModel.GpuPowerLimitUnavailableTooltip)) && IsLoaded && sender is MainViewModel vm)
            {
                LoadGpuPowerRows(vm);
                UpdateApplyLimitPanels();
                UpdateActionButtonsEnabled();
            }
        }

        private static int ModeByteToIndex(byte mode) => mode switch
        {
            0x06 => 0,
            0x00 => 1,
            0x04 => 3,
            0x05 => 4,
            _ => 2
        };

        internal void SyncFromViewModel()
        {
            PopulateModeCombo();
            if (DataContext is MainViewModel vm)
            {
                byte active = vm.IsModeSupported(vm.ActivePowerMode)
                    ? vm.ActivePowerMode
                    : vm.SupportedProfileMode(0);
                _selectedModeIndex = ModeByteToIndex(active);
            }

            LoadModeData();
        }

        private void PopulateModeCombo()
        {
            if (ComboModeSelect == null || DataContext is not MainViewModel vm) return;
            bool wasUpdating = _isUpdatingUi;
            _isUpdatingUi = true;
            try
            {
                ComboModeSelect.Items.Clear();
                foreach (byte mode in vm.SupportedPowerModes)
                {
                    int canonicalIndex = ModeByteToIndex(mode);
                    string key = PreySense.Mode.ProfileManager.ModeToProfileName(mode);
                    bool available = vm.IsModeAvailable(mode);
                    var item = new System.Windows.Controls.ComboBoxItem
                    {
                        Content = Services.LocalizationService.Get(key),
                        Tag = canonicalIndex,
                        IsEnabled = available,
                        ToolTip = available ? null : Services.LocalizationService.Get("Mode_Requires_Ac_Power")
                    };
                    if (!available)
                        System.Windows.Controls.ToolTipService.SetShowOnDisabled(item, true);
                    ComboModeSelect.Items.Add(item);
                }
            }
            finally
            {
                _isUpdatingUi = wasUpdating;
            }
        }

        private async void ComboModeSelect_SelectionChanged(object sender, System.Windows.Controls.SelectionChangedEventArgs e)
        {
            if (ComboModeSelect == null || _isUpdatingUi || !IsLoaded || ComboModeSelect.SelectedItem is not System.Windows.Controls.ComboBoxItem item || item.Tag is not int canonicalIndex) return;
            _selectedModeIndex = canonicalIndex;
            LoadModeData();
            if (DataContext is MainViewModel vm)
            {
                byte targetMode = ModeIndexToByte(_selectedModeIndex);
                if (vm.IsModeAvailable(targetMode) && targetMode != vm.PeekPendingOrActiveMode())
                {
                    try { await vm.SetModeCommand.ExecuteAsync(targetMode); }
                    catch (Exception ex) { AppLogger.Error($"ComboModeSelect_SelectionChanged: {ex}"); }
                }
            }
        }

        private static string FormatTau(int seconds)
        {
            string text = CpuPowerLimitConfiguration.FormatTauSelection(seconds);
            return text is "Off" ? Services.LocalizationService.Get("Off") : text;
        }

        private int ReadTauSeconds() =>
            CpuPowerLimitConfiguration.TauSecondsForIndex((int)Math.Round(SliderTau?.Value ?? 0));

        private string GetSelectedModeName() => _selectedModeIndex switch
        {
            0 => "Eco",
            1 => "Quiet",
            2 => "Balanced",
            3 => "Performance",
            4 => "Turbo",
            _ => "Custom"
        };

        private void LoadModeData()
        {
            if (DataContext is not MainViewModel vm) return;
            _isUpdatingUi = true;
            if (!_drafts.ContainsKey(_selectedModeIndex)) _drafts[_selectedModeIndex] = vm.TuningEditorMode(_selectedModeIndex);
            SetVerificationText(string.Empty);

            if (ComboModeSelect != null)
            {
                for (int i = 0; i < ComboModeSelect.Items.Count; i++)
                {
                    if (ComboModeSelect.Items[i] is System.Windows.Controls.ComboBoxItem item && item.Tag is int idx && idx == _selectedModeIndex)
                    {
                        if (ComboModeSelect.SelectedIndex != i)
                            ComboModeSelect.SelectedIndex = i;
                        break;
                    }
                }
            }

            int pl1 = Draft.CpuPl1Watts ?? 0;
            int pl2 = Draft.CpuPl2Watts ?? 0;
            int limitedPl1 = vm.LimitPl1ToPlatform(pl1);
            WriteClampedLimitsToEditor(limitedPl1, vm.LimitPl2(limitedPl1, pl2));

            if (SliderTau != null)
            {
                int tau = CpuPowerLimitConfiguration.SnapTauSelection(Draft.TauSeconds ?? 0);
                SliderTau.Maximum = CpuPowerLimitConfiguration.TauSliderMaximum;
                SliderTau.Value = CpuPowerLimitConfiguration.TauStepIndex(tau);
                if (LabelTau != null) LabelTau.Text = FormatTau(tau);
            }

            if (DropdownCpuBoost != null)
                DropdownCpuBoost.SelectedIndex = Math.Clamp(Draft.EffectiveCpuBoostMode ?? vm.CpuBoostForModeIndex(_selectedModeIndex), 0, 6);
            if (SwitchApplyCpuBoost != null)
                SwitchApplyCpuBoost.IsChecked = Draft.ApplyCpuBoost;

            UpdateTuningSectionsVisibility();

            LoadGpuPowerRows(vm);

            if (!Draft.CpuPl1Watts.HasValue) RowPl1.Value = double.NaN;
            if (!Draft.CpuPl2Watts.HasValue) RowPl2.Value = double.NaN;
            if (!Draft.TauSeconds.HasValue && LabelTau is not null) LabelTau.Text = string.Empty;
            if (SwitchApplyCpuLimits != null)
                SwitchApplyCpuLimits.IsChecked = Draft.ApplyCpuLimits;

            UpdateApplyLimitPanels();
            UpdateActionButtonsEnabled();
            _isUpdatingUi = false;
        }

        private void ApplyLimitsToggle_Changed(object sender, RoutedEventArgs e)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex)) return;
            Draft.ApplyCpuBoost = SwitchApplyCpuBoost?.IsChecked == true;
            Draft.ApplyCpuLimits = SwitchApplyCpuLimits?.IsChecked == true;
            Draft.ApplyGpuLimits = SwitchApplyGpuLimits?.IsChecked == true;
            UpdateApplyLimitPanels();
            UpdateActionButtonsEnabled();
        }

        private void UpdateTuningSectionsVisibility()
        {
            if (DataContext is not MainViewModel) return;

            if (BorderCpuCard != null)
                BorderCpuCard.Visibility = Visibility.Visible;

            if (BorderCpuLimits != null)
                BorderCpuLimits.Visibility = Visibility.Visible;

            if (BorderGpuPowerLimit != null)
                BorderGpuPowerLimit.Visibility = Visibility.Visible;

            UpdateApplyLimitPanels();
        }

        private void UpdateApplyLimitPanels()
        {
            if (CpuBoostPanel != null)
                CpuBoostPanel.IsEnabled = SwitchApplyCpuBoost?.IsChecked == true;
            if (CpuLimitsPanel != null)
                CpuLimitsPanel.IsEnabled = SwitchApplyCpuLimits?.IsChecked == true;
            if (DataContext is not MainViewModel vm || !_drafts.ContainsKey(_selectedModeIndex)) return;
            if (RowGpuPowerCap != null)
                RowGpuPowerCap.IsEnabled = SwitchApplyGpuLimits?.IsChecked == true && vm.GpuPowerCapState is not null;
        }

        private void UpdateActionButtonsEnabled()
        {
            if (DataContext is not MainViewModel vm) return;
            bool hasDraft = _drafts.TryGetValue(_selectedModeIndex, out var draft);
            bool cpuActive = SwitchApplyCpuLimits?.IsChecked == true;
            bool gpuPowerActive = vm.GpuPowerCapState is not null && hasDraft && draft!.ApplyGpuLimits;
            bool cpuBoostActive = SwitchApplyCpuBoost?.IsChecked == true;
            bool canAct = cpuActive || gpuPowerActive || cpuBoostActive;
            if (BtnApply != null) BtnApply.IsEnabled = canAct;
            if (BtnSave != null) BtnSave.IsEnabled = true;
            if (BtnReset != null) BtnReset.IsEnabled = canAct;
        }

        private void CommitSlider(System.Windows.Controls.Slider slider)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex)) return;
            if (ReferenceEquals(slider, SliderTau))
            {
                Draft.TauSeconds = ReadTauSeconds(); LabelTau.Text = FormatTau(Draft.TauSeconds.Value);
            }
        }

        private void LoadGpuPowerRows(MainViewModel vm)
        {
            if (!_drafts.ContainsKey(_selectedModeIndex)) return;
            bool wasUpdating = _isUpdatingUi;
            _isUpdatingUi = true;
            try
            {
                var state = vm.GpuPowerCapState;
                byte mode = ModeIndexToByte(_selectedModeIndex);
                var availability = vm.GetGpuPowerLimitAvailability(mode, Draft.GpuPowerCapWatts.HasValue);

                BorderGpuPowerLimit.Visibility = availability == GpuPowerLimitAvailability.Unsupported
                    ? Visibility.Collapsed
                    : Visibility.Visible;

                SwitchApplyGpuLimits.IsChecked = Draft.ApplyGpuLimits;
                bool canEdit = availability == GpuPowerLimitAvailability.Supported;
                SwitchApplyGpuLimits.IsEnabled = canEdit;
                RowGpuPowerCap.IsEnabled = canEdit;

                string? unavailableTip = vm.GetGpuPowerLimitUnavailableTooltip(mode, Draft.GpuPowerCapWatts.HasValue);
                BorderGpuPowerLimit.ToolTip = unavailableTip;
                GpuCapPanel.ToolTip = unavailableTip;

                RowGpuPowerCap.Minimum = state?.MinimumWatts ?? 5;
                int? target = vm.ResolveDefaultGpuPowerCapTarget(_selectedModeIndex, Draft.GpuPowerCapWatts);
                RowGpuPowerCap.Maximum = state?.MaximumWatts ?? Math.Max(5, Draft.GpuPowerCapWatts ?? 5);
                RowGpuPowerCap.Value = PreySense.Gpu.GpuPowerCap.ClampRequestedWatts(target ?? 5, (int)RowGpuPowerCap.Minimum, (int)RowGpuPowerCap.Maximum);
                RowGpuPowerCap.ValueText = target.HasValue && (state is not null || Draft.GpuPowerCapWatts.HasValue)
                    ? $"{RowGpuPowerCap.Value:0} W" : "—";
            }
            finally
            {
                _isUpdatingUi = wasUpdating;
            }
        }

        private void GpuPowerCap_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
        {
            if (!_isUpdatingUi)
            {
                int watts = PreySense.Gpu.GpuPowerCap.ClampRequestedWatts((int)Math.Round(e.NewValue), (int)RowGpuPowerCap.Minimum, (int)RowGpuPowerCap.Maximum);
                RowGpuPowerCap.ValueText = $"{watts} W";
            }
        }

        private void GpuPowerCap_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex)) return;
            int watts = PreySense.Gpu.GpuPowerCap.ClampRequestedWatts((int)Math.Round(e.NewValue), (int)RowGpuPowerCap.Minimum, (int)RowGpuPowerCap.Maximum);
            Draft.GpuPowerCapWatts = watts;
            RowGpuPowerCap.ValueText = $"{watts} W";
        }

        private (int pl1, int pl2) ReadClampedLimits(bool preferPl2)
        {
            if (DataContext is not MainViewModel vm)
                return (10, 10);

            double rawPl1 = RowPl1 is { } r1 && double.IsFinite(r1.Value) ? r1.Value : (Draft.CpuPl1Watts ?? 10);
            int pl1 = vm.LimitPl1ToPlatform((int)Math.Round(rawPl1));
            double rawPl2 = RowPl2 is { } r2 && double.IsFinite(r2.Value) ? r2.Value : (Draft.CpuPl2Watts ?? pl1);
            int pl2 = (int)Math.Round(rawPl2);
            if (preferPl2 && pl2 < pl1)
                pl1 = vm.LimitPl1ToPlatform(pl2);
            pl2 = vm.LimitPl2(pl1, pl2);
            return (pl1, pl2);
        }

        private void WriteClampedLimitsToEditor(int pl1, int pl2)
        {
            bool wasUpdating = _isUpdatingUi;
            _isUpdatingUi = true;
            if (RowPl1 != null) RowPl1.Value = pl1;
            if (RowPl2 != null) RowPl2.Value = pl2;
            _isUpdatingUi = wasUpdating;
        }

        private void StoreModeLimits(int pl1, int pl2)
        {
            if (DataContext is not MainViewModel vm) return;
            switch (_selectedModeIndex)
            {
                case 0: vm.CustomEcoPl1 = pl1; vm.CustomEcoPl2 = pl2; break;
                case 1: vm.CustomQuietPl1 = pl1; vm.CustomQuietPl2 = pl2; break;
                case 2: vm.CustomBalancedPl1 = pl1; vm.CustomBalancedPl2 = pl2; break;
                case 3: vm.CustomPerfPl1 = pl1; vm.CustomPerfPl2 = pl2; break;
                case 4: vm.CustomTurboPl1 = pl1; vm.CustomTurboPl2 = pl2; break;
            }
        }

        private void RowPl1_LostFocus(object sender, RoutedEventArgs e)
        {
            if (_isUpdatingUi || DataContext is not MainViewModel vm || !vm.IsHardwareTuningEnabled) return;
            Draft.CpuPl1Watts = double.IsFinite(RowPl1.Value) ? (int)RowPl1.Value : null;
            Draft.CpuPl2Watts = double.IsFinite(RowPl2.Value) ? (int)RowPl2.Value : null;
            if (!Draft.CpuPl1Watts.HasValue || !Draft.CpuPl2Watts.HasValue) return;
            var (pl1, pl2) = ReadClampedLimits(preferPl2: false);
            WriteClampedLimitsToEditor(pl1, pl2);
            StoreModeLimits(pl1, pl2);
            Draft.CpuPl1Watts = pl1; Draft.CpuPl2Watts = pl2;
        }

        private void RowPl2_LostFocus(object sender, RoutedEventArgs e)
        {
            if (_isUpdatingUi || DataContext is not MainViewModel vm || !vm.IsHardwareTuningEnabled) return;
            Draft.CpuPl1Watts = double.IsFinite(RowPl1.Value) ? (int)RowPl1.Value : null;
            Draft.CpuPl2Watts = double.IsFinite(RowPl2.Value) ? (int)RowPl2.Value : null;
            if (!Draft.CpuPl1Watts.HasValue || !Draft.CpuPl2Watts.HasValue) return;
            var (pl1, pl2) = ReadClampedLimits(preferPl2: true);
            WriteClampedLimitsToEditor(pl1, pl2);
            StoreModeLimits(pl1, pl2);
            Draft.CpuPl1Watts = pl1; Draft.CpuPl2Watts = pl2;
        }

        private void SliderTau_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
        {
            if (SliderTau == null || LabelTau == null) return;
            LabelTau.Text = FormatTau(ReadTauSeconds());
        }

        private void SliderTau_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
        {
            if (SliderTau == null || LabelTau == null) return;
            int val = ReadTauSeconds();
            LabelTau.Text = FormatTau(val);

            if (!_isUpdatingUi && DataContext is MainViewModel vm && vm.IsHardwareTuningEnabled)
            {
                Draft.TauSeconds = val;
                vm.SetTauForModeIndex(_selectedModeIndex, val);
            }
        }

        private async void ResetButton_Click(object sender, RoutedEventArgs e)
        {
            if (DataContext is not MainViewModel vm) return;
            if (!vm.IsHardwareTuningEnabled || vm.IsBusy)
            {
                SetVerificationText(
                    vm.IsBusy
                        ? Services.LocalizationService.Get("Tuning_is_busy_Try_again_in_a_moment")
                        : Services.LocalizationService.Get("Tuning_is_unavailable_until_factory_defaults_are_ready"),
                    TryFindResource("WarningTextBrush") as Brush);
                return;
            }

            string modeName = Services.LocalizationService.Get(GetSelectedModeName());
            var confirmation = new CustomModalDialog
            {
                Owner = this,
                Title = Services.LocalizationService.WindowTitle("Reset_Mode"),
                HeaderSubtitle = Services.LocalizationService.WindowSubtitle("Reset_Mode"),
                Message = Services.LocalizationService.Format("Reset_0_to_factory_power_settings_and_apply_them_now", modeName),
                ConfirmText = Services.LocalizationService.Get("Reset_Apply"),
                CancelText = Services.LocalizationService.Get("Cancel"),
                ShowCancelButton = true
            };
            if (confirmation.ShowDialog() != true)
                return;

            bool resetGpuCap = vm.GpuPowerCapState is not null || Draft.GpuPowerCapWatts.HasValue;
            _isUpdatingUi = true;
            vm.ResetModeToCapturedFactoryDefaults(_selectedModeIndex);
            _drafts[_selectedModeIndex] = vm.FactoryTuningMode(_selectedModeIndex) ?? new();
            Draft.ApplyCpuLimits = false;
            Draft.ApplyCpuBoost = false;
            Draft.ApplyGpuLimits = false;
            _isUpdatingUi = false;
            LoadModeData();

            // Write factory CPU/GPU once, then persist with every apply switch off.
            SetVerificationText(string.Empty);
            var (pl1, pl2, tau) = StoreEditorSettings(vm, updateActiveValues: true);
            byte mode = ModeIndexToByte(_selectedModeIndex);
            BtnApply.IsEnabled = BtnSave.IsEnabled = BtnReset.IsEnabled = false;
            ComboModeSelect.IsEnabled = TuningScroll.IsEnabled = false;
            try
            {
                bool verified = await vm.ApplyTuningProfileAsync(mode, pl1, pl2, tau,
                    persist: true,
                    applyCpuLimits: true, persistApplySwitches: false, restoreMsrToStaticFloor: true,
                    manageGpuPowerCap: resetGpuCap);
                Draft.ApplyCpuLimits = false;
                LoadModeData();
                string message = verified
                    ? Services.LocalizationService.Get("Applied_and_read_back_successfully")
                    : (string.IsNullOrWhiteSpace(vm.DiagnosticMessage)
                        ? Services.LocalizationService.Get("Could_not_apply")
                        : vm.DiagnosticMessage);
                SetVerificationText(message, TryFindResource(verified ? "SuccessTextBrush" : "WarningTextBrush") as Brush);
                _verificationTimer.Stop();
                if (IsLoaded) _verificationTimer.Start();
            }
            catch (Exception ex)
            {
                AppLogger.Error($"ResetButton_Click: {ex}");
                SetVerificationText(ex.Message, TryFindResource("WarningTextBrush") as Brush);
            }
            finally
            {
                UpdateActionButtonsEnabled();
                ComboModeSelect.IsEnabled = TuningScroll.IsEnabled = true;
            }
        }

        private async void ApplyButton_Click(object sender, RoutedEventArgs e)
        {
            await ApplySelectedModeAsync();
        }

        private async System.Threading.Tasks.Task ApplySelectedModeAsync(bool persist = false)
        {
            if (DataContext is not MainViewModel vm) return;
            if (!vm.IsHardwareTuningEnabled || vm.IsBusy)
            {
                SetVerificationText(
                    vm.IsBusy
                        ? Services.LocalizationService.Get("Tuning_is_busy_Try_again_in_a_moment")
                        : Services.LocalizationService.Get("Tuning_is_unavailable_until_factory_defaults_are_ready"),
                    TryFindResource("WarningTextBrush") as Brush);
                return;
            }
            SetVerificationText(string.Empty);
            RowPl1.CommitText(notify: false); RowPl2.CommitText(notify: false);
            bool applyCpuLimits = SwitchApplyCpuLimits?.IsChecked == true;
            bool applyCpuBoost = SwitchApplyCpuBoost?.IsChecked == true;
            Draft.ApplyCpuBoost = SwitchApplyCpuBoost?.IsChecked == true;
            Draft.ApplyCpuLimits = SwitchApplyCpuLimits?.IsChecked == true;
            Draft.CpuPl1Watts = double.IsFinite(RowPl1.Value) ? (int)RowPl1.Value : null;
            Draft.CpuPl2Watts = double.IsFinite(RowPl2.Value) ? (int)RowPl2.Value : null;
            Draft.TauSeconds = ReadTauSeconds();

            byte selectedMode = ModeIndexToByte(_selectedModeIndex);
            bool manageGpuCap = vm.GetGpuPowerLimitAvailability(selectedMode, Draft.GpuPowerCapWatts.HasValue) == GpuPowerLimitAvailability.Supported;
            Draft.ApplyGpuLimits = SwitchApplyGpuLimits.IsChecked == true;
            bool applyGpuPower = Draft.ApplyGpuLimits;
            int? gpuPowerCapWatts = manageGpuCap && applyGpuPower ? (int)RowGpuPowerCap.Value : null;
            if (!persist && !applyCpuLimits && gpuPowerCapWatts is null && !applyCpuBoost)
            {
                SetVerificationText(Services.LocalizationService.Get("Turn_on_CPU_limits_GPU_limits_or_CPU_boost_first"),
                    TryFindResource("WarningTextBrush") as Brush);
                return;
            }
            if (applyCpuLimits && !Draft.HasCpuLimitValues)
            {
                SetVerificationText(Services.LocalizationService.Get("Set_CPU_limits_and_time_limit_before_applying"),
                    TryFindResource("WarningTextBrush") as Brush);
                return;
            }
            var (pl1, pl2, tau) = StoreEditorSettings(vm, updateActiveValues: true);
            byte mode = ModeIndexToByte(_selectedModeIndex);
            BtnApply.IsEnabled = BtnSave.IsEnabled = BtnReset.IsEnabled = false;
            ComboModeSelect.IsEnabled = TuningScroll.IsEnabled = false;
            try
            {
                bool verified = await vm.ApplyTuningProfileAsync(mode, pl1, pl2, tau,
                    persist,
                    applyCpuLimits,
                    applyCpuBoost: applyCpuBoost,
                    gpuPowerCapWatts: gpuPowerCapWatts, manageGpuPowerCap: manageGpuCap);
                string message = verified
                    ? Services.LocalizationService.Get(!applyCpuLimits && gpuPowerCapWatts is null && !applyCpuBoost
                        ? "Saved_Disabled_tuning_sections_were_skipped" : "Applied_and_read_back_successfully")
                    : (string.IsNullOrWhiteSpace(vm.DiagnosticMessage)
                        ? Services.LocalizationService.Get("Could_not_apply")
                        : vm.DiagnosticMessage);
                SetVerificationText(message, TryFindResource(verified ? "SuccessTextBrush" : "WarningTextBrush") as Brush);

                _verificationTimer.Stop();
                if (IsLoaded) _verificationTimer.Start();
            }
            catch (Exception ex)
            {
                AppLogger.Error($"ApplySelectedModeAsync: {ex}");
                SetVerificationText(ex.Message, TryFindResource("WarningTextBrush") as Brush);
            }
            finally
            {
                UpdateActionButtonsEnabled();
                ComboModeSelect.IsEnabled = TuningScroll.IsEnabled = true;
            }
        }

        private async void SaveButton_Click(object sender, RoutedEventArgs e)
        {
            await ApplySelectedModeAsync(persist: true);
        }

        private (int Pl1, int Pl2, int Tau) StoreEditorSettings(MainViewModel vm, bool updateActiveValues)
        {
            var (pl1, pl2) = ReadClampedLimits(preferPl2: false);
            int tau = ReadTauSeconds();
            WriteClampedLimitsToEditor(pl1, pl2);
            StoreModeLimits(pl1, pl2);
            vm.SetTauForModeIndex(_selectedModeIndex, tau);
            StoreCpuBoost(vm);
            Draft.CpuBoostMode = vm.CpuBoostForModeIndex(_selectedModeIndex);
            Draft.CpuBoost = Draft.CpuBoostMode > 0;
            if (updateActiveValues)
            {
                vm.Pl1Watts = pl1;
                vm.Pl2Watts = pl2;
            }
            return (pl1, pl2, tau);
        }

        private void StoreCpuBoost(MainViewModel vm)
        {
            int boost = Math.Clamp(DropdownCpuBoost?.SelectedIndex ?? 1, 0, 6);
            vm.SetCpuBoostForModeIndex(_selectedModeIndex, boost);
            Draft.CpuBoostMode = boost;
            Draft.CpuBoost = boost > 0;
        }

        private void CpuBoostDropdown_Changed(object sender, System.Windows.Controls.SelectionChangedEventArgs e)
        {
            if (_isUpdatingUi || DataContext is not MainViewModel vm)
                return;
            int boost = Math.Clamp(DropdownCpuBoost.SelectedIndex, 0, 6);
            vm.SetCpuBoostForModeIndex(_selectedModeIndex, boost);
            Draft.CpuBoostMode = boost;
            Draft.CpuBoost = boost > 0;
        }

        private static byte ModeIndexToByte(int modeIndex) => MainViewModel.ModeIndexToByte(modeIndex);
    }
}
