using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Windows;
using System.Windows.Media;
using PreySense.Core.Configuration;
using PreySense.Core.Driver;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.Controls;
using PreySense.Frontend.ViewModels;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Frontend.Views
{
    public partial class ModeSettingsWindow : Window
    {
        private int _selectedModeIndex = 2; // 0=Eco, 1=Quiet, 2=Balanced, 3=Perf, 4=Turbo
        private bool _isUpdatingUi;
        private readonly Dictionary<int, ModeTuningConfig> _drafts = new();
        private ProcessorPolicyBaselineInfo? _baseline;
        private bool _processorPolicyAppliedInSession;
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
            PopulateWindowsPowerModeChoices();
            DropdownWindowsPowerMode.SelectionChanged += WindowsPowerModeDropdown_Changed;
            DropdownSchedulingPolicy.ItemsSource = MainViewModel.SchedulingPolicyOptionKeys;
            DropdownSchedulingPolicy.SelectionChanged += SchedulingPolicyDropdown_Changed;
            Services.LocalizationService.Instance.LanguageChanged += OnLanguageChanged;
            Closed += (_, _) =>
            {
                _verificationTimer.Stop();
                if (DataContext is MainViewModel vm)
                    vm.PropertyChanged -= OnTuningVmPropertyChanged;
                DropdownCpuBoost.SelectionChanged -= CpuBoostDropdown_Changed;
                DropdownWindowsPowerMode.SelectionChanged -= WindowsPowerModeDropdown_Changed;
                DropdownSchedulingPolicy.SelectionChanged -= SchedulingPolicyDropdown_Changed;
                Services.LocalizationService.Instance.LanguageChanged -= OnLanguageChanged;
                DataContext = null;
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
                    await RefreshBaselineAsync(vm);
                    await vm.RefreshGpuPowerCapAsync(allowWake: true);
                    await vm.RefreshAdapterPowerLimitAsync();
                    if (IsLoaded)
                    {
                        LoadProcessorPolicyRows(vm);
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

        private void AdapterPowerLimit_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
            PreySense.Frontend.Services.AdapterPowerLimitSliderHelper.OnDraftValueChanged(this, e);

        private async void AdapterPowerLimit_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
            await PreySense.Frontend.Services.AdapterPowerLimitSliderHelper.OnValueChangedAsync(this, e);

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
            else if ((e.PropertyName is nameof(MainViewModel.IntelEpoOverrideStatus)
                or nameof(MainViewModel.IsIntelEpoConflictDetected)) && IsLoaded && sender is MainViewModel epoVm)
            {
                _ = RefreshBaselineAndReloadAsync(epoVm);
            }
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
                if (vm.ProcessorSchemeStore is not null)
                    _baseline = vm.ReadProcessorPolicyBaseline();

                byte active = vm.IsModeSupported(vm.ActivePowerMode)
                    ? vm.ActivePowerMode
                    : vm.SupportedProfileMode(0);
                _selectedModeIndex = ModeByteToIndex(active);
            }

            LoadModeData();
        }

        private async System.Threading.Tasks.Task RefreshBaselineAsync(MainViewModel vm)
        {
            var baseline = vm.ProcessorSchemeStore is not null
                ? vm.ReadProcessorPolicyBaseline()
                : await System.Threading.Tasks.Task.Run(() => vm.ReadProcessorPolicyBaseline());
            if (IsLoaded)
                _baseline = baseline;
        }

        private async System.Threading.Tasks.Task RefreshBaselineAndReloadAsync(MainViewModel vm)
        {
            await RefreshBaselineAsync(vm);
            if (!IsLoaded || DataContext is not MainViewModel)
                return;
            bool wasUpdating = _isUpdatingUi;
            _isUpdatingUi = true;
            try
            {
                LoadProcessorPolicyRows(vm);
            }
            finally
            {
                _isUpdatingUi = wasUpdating;
            }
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
            if (!_drafts.ContainsKey(_selectedModeIndex))
            {
                var draft = vm.TuningEditorMode(_selectedModeIndex);
                vm.PopulateProcessorPolicyDraft(_selectedModeIndex, draft);
                _drafts[_selectedModeIndex] = draft;
            }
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

            RowPl1.Watts = Draft.CpuPl1Watts;
            RowPl2.Watts = Draft.CpuPl2Watts;

            if (SliderTau != null)
            {
                int tau = CpuPowerLimitConfiguration.SnapTauSelection(Draft.TauSeconds ?? 0);
                SliderTau.Maximum = CpuPowerLimitConfiguration.TauSliderMaximum;
                SliderTau.Value = CpuPowerLimitConfiguration.TauStepIndex(tau);
                if (LabelTau != null) LabelTau.Text = FormatTau(tau);
            }

            if (SwitchApplyCpuBoost != null)
                SwitchApplyCpuBoost.IsChecked = Draft.ApplyCpuBoost;

            UpdateTuningSectionsVisibility();

            LoadGpuPowerRows(vm);

            if (!Draft.TauSeconds.HasValue && LabelTau is not null) LabelTau.Text = string.Empty;
            if (SwitchApplyCpuLimits != null)
                SwitchApplyCpuLimits.IsChecked = Draft.ApplyCpuLimits;

            byte currentMode = ModeIndexToByte(_selectedModeIndex);
            if (SwitchApplyWindowsPowerMode != null)
                SwitchApplyWindowsPowerMode.IsChecked = Draft.ApplyWindowsPowerMode;
            if (DropdownWindowsPowerMode != null)
            {
                var resolved = Draft.WindowsPowerMode is WindowsPowerMode.Efficiency or WindowsPowerMode.Balanced or WindowsPowerMode.Performance
                    ? Draft.WindowsPowerMode.Value
                    : WindowsPowerPolicy.DefaultFor(currentMode);
                DropdownWindowsPowerMode.SelectedIndex = (int)resolved;
            }

            LoadProcessorPolicyRows(vm);

            UpdateApplyLimitPanels();
            UpdateActionButtonsEnabled();
            _isUpdatingUi = false;
        }

        private void ApplyLimitsToggle_Changed(object sender, RoutedEventArgs e)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex)) return;
            Draft.ApplyCpuBoost = SwitchApplyCpuBoost?.IsChecked == true;
            Draft.ApplyCpuLimits = SwitchApplyCpuLimits?.IsChecked == true;
            Draft.ApplyCpuProcessorPolicy = SwitchApplyCpuProcessorPolicy?.IsChecked == true;
            Draft.ApplyGpuLimits = SwitchApplyGpuLimits?.IsChecked == true;
            Draft.ApplyWindowsPowerMode = SwitchApplyWindowsPowerMode?.IsChecked == true;
            UpdateApplyLimitPanels();
            UpdateActionButtonsEnabled();
        }

        private async void IntelEpoOwnership_Changed(object sender, RoutedEventArgs e)
        {
            if (DataContext is MainViewModel vm &&
                e.OriginalSource is System.Windows.Controls.Primitives.ToggleButton toggle &&
                toggle.IsChecked.HasValue && toggle.IsChecked.Value != vm.IsIntelEpoOwnershipEnabled &&
                vm.ToggleIntelEpoOwnershipCommand.CanExecute(null))
            {
                await vm.ToggleIntelEpoOwnershipCommand.ExecuteAsync(null);
            }
        }

        private void UpdateTuningSectionsVisibility()
        {
            if (DataContext is not MainViewModel vm) return;

            if (BorderCpuCard != null)
                BorderCpuCard.Visibility = Visibility.Visible;

            if (BorderCpuLimits != null)
                BorderCpuLimits.Visibility = Visibility.Visible;

            if (BorderCpuProcessorPolicy != null)
                BorderCpuProcessorPolicy.Visibility = Visibility.Visible;

            bool isHybrid = vm.IsHybridCpuTopology;
            UpdateProcessorPolicyTitles(isHybrid);
            if (RowECoreMaxFrequency != null)
                RowECoreMaxFrequency.Visibility = isHybrid ? Visibility.Visible : Visibility.Collapsed;
            if (RowECoreEpp != null)
                RowECoreEpp.Visibility = isHybrid ? Visibility.Visible : Visibility.Collapsed;
            if (SchedulingPanel != null)
                SchedulingPanel.Visibility = isHybrid ? Visibility.Visible : Visibility.Collapsed;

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
            bool processorPolicyEnabled = SwitchApplyCpuProcessorPolicy?.IsChecked == true;
            if (CpuProcessorPolicyPanel != null)
                CpuProcessorPolicyPanel.IsEnabled = processorPolicyEnabled;
            if (RowPCoreMaxFrequency != null)
                RowPCoreMaxFrequency.IsEnabled = processorPolicyEnabled;
            if (RowECoreMaxFrequency != null)
                RowECoreMaxFrequency.IsEnabled = processorPolicyEnabled;
            if (RowPCoreEpp != null)
                RowPCoreEpp.IsEnabled = processorPolicyEnabled;
            if (RowECoreEpp != null)
                RowECoreEpp.IsEnabled = processorPolicyEnabled;
            if (WindowsPowerModePanel != null)
                WindowsPowerModePanel.IsEnabled = SwitchApplyWindowsPowerMode?.IsChecked == true;
            if (DataContext is not MainViewModel vm || !_drafts.ContainsKey(_selectedModeIndex)) return;
            if (RowGpuPowerCap != null)
                RowGpuPowerCap.IsEnabled = SwitchApplyGpuLimits?.IsChecked == true &&
                    vm.GetGpuPowerLimitAvailability(ModeIndexToByte(_selectedModeIndex), Draft.GpuPowerCapWatts.HasValue) == GpuPowerLimitAvailability.Supported;
        }

        private bool HasActiveProcessorPolicyToRestore(MainViewModel vm) =>
            _processorPolicyAppliedInSession ||
            vm.SavedTuningMode(_selectedModeIndex).ApplyCpuProcessorPolicy ||
            vm.SavedTuningMode(_selectedModeIndex).ApplyCpuBoost;

        private void UpdateActionButtonsEnabled()
        {
            if (DataContext is not MainViewModel vm) return;
            bool hasDraft = _drafts.TryGetValue(_selectedModeIndex, out var draft);
            bool cpuActive = SwitchApplyCpuLimits?.IsChecked == true;
            bool gpuPowerActive = hasDraft && draft!.ApplyGpuLimits &&
                vm.GetGpuPowerLimitAvailability(ModeIndexToByte(_selectedModeIndex), draft.GpuPowerCapWatts.HasValue) == GpuPowerLimitAvailability.Supported;
            bool cpuBoostActive = SwitchApplyCpuBoost?.IsChecked == true;
            bool cpuProcessorPolicyActive = SwitchApplyCpuProcessorPolicy?.IsChecked == true;
            bool cpuProcessorPolicyRestorePending = !cpuProcessorPolicyActive && HasActiveProcessorPolicyToRestore(vm);
            bool winPowerActive = SwitchApplyWindowsPowerMode?.IsChecked == true;
            bool canAct = cpuActive || gpuPowerActive || cpuBoostActive || cpuProcessorPolicyActive || cpuProcessorPolicyRestorePending || winPowerActive;
            if (BtnApply != null) BtnApply.IsEnabled = canAct;
            if (BtnSave != null) BtnSave.IsEnabled = true;
            if (BtnReset != null) BtnReset.IsEnabled = vm.IsHardwareTuningEnabled && !vm.IsBusy;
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

        private (int pl1, int pl2) ReadClampedLimits()
        {
            if (DataContext is not MainViewModel vm)
                return (10, 10);

            int pl1 = vm.LimitPl1ToPlatform(RowPl1.Watts ?? Draft.CpuPl1Watts ?? 10);
            int pl2 = vm.LimitPl2(pl1, RowPl2.Watts ?? Draft.CpuPl2Watts ?? pl1);
            return (pl1, pl2);
        }

        private void WriteClampedLimitsToEditor(int pl1, int pl2)
        {
            bool wasUpdating = _isUpdatingUi;
            _isUpdatingUi = true;
            if (RowPl1 != null) RowPl1.Watts = pl1;
            if (RowPl2 != null) RowPl2.Watts = pl2;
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

        private void CpuLimitsCommitted(object sender, EventArgs e)
        {
            if (_isUpdatingUi || DataContext is not MainViewModel vm || !vm.IsHardwareTuningEnabled) return;
            Draft.CpuPl1Watts = RowPl1.Watts;
            Draft.CpuPl2Watts = RowPl2.Watts;
            if (!Draft.CpuPl1Watts.HasValue || !Draft.CpuPl2Watts.HasValue) return;
            var (pl1, pl2) = ReadClampedLimits();
            WriteClampedLimitsToEditor(pl1, pl2);
            Draft.CpuPl1Watts = pl1;
            Draft.CpuPl2Watts = pl2;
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
            Draft.CpuBoostMode = null;
            Draft.CpuBoost = null;
            ClearProcessorPolicyDraft(Draft);
            _processorPolicyAppliedInSession = false;
            Draft.ApplyGpuLimits = false;
            Draft.ApplyWindowsPowerMode = true;
            Draft.WindowsPowerMode = WindowsPowerPolicy.DefaultFor(ModeIndexToByte(_selectedModeIndex));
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
                var store = vm.TuningConfigurationStore ?? ProfileManager.ConfigurationStore ?? ConfigurationService.Instance;
                store.Update(cfg =>
                {
                    if (WindowsPowerPolicy.SettingsFor(cfg.Tuning, mode) is { } profile)
                    {
                        profile.ApplyWindowsPowerMode = true;
                        profile.WindowsPowerMode = null;
                        profile.ApplyCpuBoost = false;
                        profile.CpuBoostMode = null;
                        profile.CpuBoost = null;
                        ClearProcessorPolicyDraft(profile);
                    }
                });
                await vm.ApplyWindowsPowerPolicyAsync(mode);
                await vm.ApplyCpuProcessorPolicyForModeAsync(mode);
                Draft.ApplyCpuLimits = false;
                Draft.ApplyCpuBoost = false;
                Draft.CpuBoostMode = null;
                Draft.CpuBoost = null;
                ClearProcessorPolicyDraft(Draft);
                Draft.ApplyWindowsPowerMode = true;
                Draft.WindowsPowerMode = WindowsPowerPolicy.DefaultFor(mode);
                await RefreshBaselineAsync(vm);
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
            bool applyCpuLimits = SwitchApplyCpuLimits?.IsChecked == true;
            bool applyCpuBoost = SwitchApplyCpuBoost?.IsChecked == true;
            Draft.ApplyCpuBoost = SwitchApplyCpuBoost?.IsChecked == true;
            Draft.ApplyCpuLimits = SwitchApplyCpuLimits?.IsChecked == true;
            Draft.CpuPl1Watts = RowPl1.Watts;
            Draft.CpuPl2Watts = RowPl2.Watts;
            Draft.TauSeconds = ReadTauSeconds();

            byte selectedMode = ModeIndexToByte(_selectedModeIndex);
            bool manageGpuCap = vm.GetGpuPowerLimitAvailability(selectedMode, Draft.GpuPowerCapWatts.HasValue) == GpuPowerLimitAvailability.Supported;
            Draft.ApplyGpuLimits = SwitchApplyGpuLimits.IsChecked == true;
            bool applyGpuPower = Draft.ApplyGpuLimits;
            int? gpuPowerCapWatts = manageGpuCap && applyGpuPower ? (int)RowGpuPowerCap.Value : null;
            bool applyWindowsPowerMode = SwitchApplyWindowsPowerMode?.IsChecked == true;
            Draft.ApplyWindowsPowerMode = applyWindowsPowerMode;
            WindowsPowerMode selectedWinPowerMode = DropdownWindowsPowerMode?.SelectedIndex is int wpIdx and >= 0 and <= 2
                ? (WindowsPowerMode)wpIdx
                : WindowsPowerPolicy.DefaultFor(selectedMode);
            Draft.WindowsPowerMode = selectedWinPowerMode;

            bool applyCpuProcessorPolicy = SwitchApplyCpuProcessorPolicy?.IsChecked == true;
            bool shouldRestoreProcessorPolicy = !applyCpuProcessorPolicy && HasActiveProcessorPolicyToRestore(vm);
            SyncProcessorPolicyToDraft(vm, applyCpuProcessorPolicy);

            if (!persist && !applyCpuLimits && gpuPowerCapWatts is null && !applyCpuBoost && !applyWindowsPowerMode && !applyCpuProcessorPolicy && !shouldRestoreProcessorPolicy)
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
                bool verified;
                if (!persist && !applyCpuLimits && gpuPowerCapWatts is null && (vm.CpuBoostWriter is null || !applyCpuBoost))
                {
                    verified = true;
                    if (vm.ActivePowerMode == mode)
                    {
                        if (applyWindowsPowerMode)
                            verified &= await System.Threading.Tasks.Task.Run(() =>
                                WindowsPowerModeService.Apply(selectedWinPowerMode, vm.IsAcConnected ? PowerSourceKind.Ac : PowerSourceKind.Battery));
                        verified &= await ApplyAndTrackProcessorPolicyDraftAsync(vm, applyCpuProcessorPolicy || applyCpuBoost);
                    }
                }
                else
                {
                    verified = await vm.ApplyTuningProfileAsync(mode, pl1, pl2, tau,
                        persist,
                        applyCpuLimits,
                        applyCpuBoost: applyCpuBoost,
                        gpuPowerCapWatts: gpuPowerCapWatts, manageGpuPowerCap: manageGpuCap);
                    if (persist)
                    {
                        var store = vm.TuningConfigurationStore ?? ProfileManager.ConfigurationStore ?? ConfigurationService.Instance;
                        store.Update(cfg =>
                        {
                            if (WindowsPowerPolicy.SettingsFor(cfg.Tuning, mode) is { } profile)
                            {
                                profile.ApplyWindowsPowerMode = applyWindowsPowerMode;
                                profile.WindowsPowerMode = selectedWinPowerMode;
                                profile.ApplyCpuBoost = applyCpuBoost;
                                profile.CpuBoostMode = Draft.CpuBoostMode;
                                profile.CpuBoost = Draft.CpuBoostMode is int b ? b > 0 : null;
                                CopyProcessorPolicyFields(Draft, profile);
                            }
                        });
                        if (applyWindowsPowerMode)
                            await vm.ApplyWindowsPowerPolicyAsync(mode);
                        if (vm.ActivePowerMode == mode)
                        {
                            bool policyVerified = vm.TuningConfigurationReader is null
                                ? await vm.ApplyCpuProcessorPolicyForModeAsync(mode)
                                : await vm.ApplyProcessorPolicyDraftAsync(Draft);
                            verified &= policyVerified;
                            if (policyVerified)
                                _processorPolicyAppliedInSession = applyCpuProcessorPolicy || applyCpuBoost;
                        }
                    }
                    else if (verified && vm.ActivePowerMode == mode)
                    {
                        if (applyWindowsPowerMode)
                            verified &= await System.Threading.Tasks.Task.Run(() =>
                                WindowsPowerModeService.Apply(selectedWinPowerMode, vm.IsAcConnected ? PowerSourceKind.Ac : PowerSourceKind.Battery));
                        if (verified)
                            verified &= await ApplyAndTrackProcessorPolicyDraftAsync(vm, applyCpuProcessorPolicy || applyCpuBoost);
                    }
                }
                bool hadAnyAction = applyCpuLimits || gpuPowerCapWatts is not null || applyCpuBoost
                    || applyWindowsPowerMode || applyCpuProcessorPolicy || shouldRestoreProcessorPolicy;
                string message = verified
                    ? Services.LocalizationService.Get(!hadAnyAction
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
            var (pl1, pl2) = ReadClampedLimits();
            int tau = ReadTauSeconds();
            WriteClampedLimitsToEditor(pl1, pl2);
            StoreModeLimits(pl1, pl2);
            vm.SetTauForModeIndex(_selectedModeIndex, tau);
            StoreCpuBoost(vm);
            if (updateActiveValues)
            {
                vm.Pl1Watts = pl1;
                vm.Pl2Watts = pl2;
            }
            return (pl1, pl2, tau);
        }

        private void StoreCpuBoost(MainViewModel vm)
        {
            if (Draft.CpuBoostMode is int boost)
                vm.SetCpuBoostForModeIndex(_selectedModeIndex, boost);
        }

        private void CpuBoostDropdown_Changed(object sender, System.Windows.Controls.SelectionChangedEventArgs e)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex))
                return;
            int boost = DropdownCpuBoost.SelectedIndex;
            if (boost < 0 || boost > 6) return;
            var resolved = Services.ProcessorPolicyDisplayHelper.ResolveModeBoost(_baseline?.BoostMode, Draft.ApplyCpuBoost, Draft.CpuBoostMode);
            Draft.CpuBoostMode = boost == resolved.InheritedValue ? null : boost;
            Draft.CpuBoost = Draft.CpuBoostMode is int mode ? mode > 0 : null;
            if (DataContext is MainViewModel vm)
                RefreshBoostControl(vm);
            UpdateActionButtonsEnabled();
        }

        private void CpuBoost_ResetRequested(object? sender, EventArgs e)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex) || DataContext is not MainViewModel vm)
                return;
            Draft.CpuBoostMode = null;
            Draft.CpuBoost = null;
            RefreshBoostControl(vm);
            UpdateActionButtonsEnabled();
        }

        private void OnLanguageChanged(object? sender, EventArgs e)
        {
            PopulateWindowsPowerModeChoices();
            if (DataContext is MainViewModel vm)
            {
                bool wasUpdating = _isUpdatingUi;
                _isUpdatingUi = true;
                try { LoadProcessorPolicyRows(vm); }
                finally { _isUpdatingUi = wasUpdating; }
            }
            else
            {
                UpdateProcessorPolicyTitles(true);
            }
        }

        private void LoadProcessorPolicyRows(MainViewModel vm)
        {
            if (!_drafts.ContainsKey(_selectedModeIndex))
                return;

            bool wasUpdating = _isUpdatingUi;
            _isUpdatingUi = true;
            try
            {
                if (SwitchApplyCpuProcessorPolicy != null)
                    SwitchApplyCpuProcessorPolicy.IsChecked = Draft.ApplyCpuProcessorPolicy;

                RefreshBoostControl(vm);
                RefreshFrequencyRow(RowPCoreMaxFrequency, _baseline?.PCoreMaxFrequencyMhz, Draft.CpuPCoreMaxFrequencyMhz);
                RefreshFrequencyRow(RowECoreMaxFrequency, _baseline?.ECoreMaxFrequencyMhz, Draft.CpuECoreMaxFrequencyMhz);
                RefreshEppRow(RowPCoreEpp, _baseline?.PCoreEpp, Draft.CpuPCoreEpp);
                RefreshEppRow(RowECoreEpp, _baseline?.ECoreEpp, Draft.CpuECoreEpp);
                RefreshSchedulingRow();
                UpdateProcessorPolicyTitles(vm.IsHybridCpuTopology);
            }
            finally
            {
                _isUpdatingUi = wasUpdating;
            }
        }

        private void RefreshBoostControl(MainViewModel vm)
        {
            if (DropdownCpuBoost == null) return;
            bool wasUpdating = _isUpdatingUi;
            _isUpdatingUi = true;
            try
            {
                var resolved = Services.ProcessorPolicyDisplayHelper.ResolveModeBoost(
                    _baseline?.BoostMode,
                    Draft.ApplyCpuBoost,
                    Draft.CpuBoostMode);
                DropdownCpuBoost.SelectedIndex = resolved.SelectedIndex;
                DropdownCpuBoost.StateText = resolved.StateText;
                DropdownCpuBoost.IsOverridden = resolved.IsOverridden;
                DropdownCpuBoost.CanReset = resolved.CanReset;
                DropdownCpuBoost.ResetToolTip = Services.LocalizationService.Get("Reset_To_Default");
                DropdownCpuBoost.ToolTip = resolved.ToolTip;
            }
            finally
            {
                _isUpdatingUi = wasUpdating;
            }
        }

        private void RefreshFrequencyRow(SettingSliderRow? row, ProcessorPolicyControlBaseline? control, int? explicitValue)
        {
            if (row == null) return;
            bool wasUpdating = _isUpdatingUi;
            _isUpdatingUi = true;
            try
            {
                var resolved = Services.ProcessorPolicyDisplayHelper.ResolveModeSlider(
                    control, explicitValue, fallbackValue: 0, Services.ProcessorPolicyDisplayHelper.FormatFrequencyMhz);
                Services.ProcessorPolicyDisplayHelper.ApplyFrequencyDisplay(row, control, resolved);
            }
            finally
            {
                _isUpdatingUi = wasUpdating;
            }
        }

        private void RefreshEppRow(SettingSliderRow? row, ProcessorPolicyControlBaseline? control, int? explicitValue)
        {
            if (row == null) return;
            bool wasUpdating = _isUpdatingUi;
            _isUpdatingUi = true;
            try
            {
                var resolved = Services.ProcessorPolicyDisplayHelper.ResolveModeSlider(
                    control, explicitValue, fallbackValue: 50, Services.ProcessorPolicyDisplayHelper.FormatEppPercent);
                row.Value = Math.Clamp(resolved.DisplayValue, 0, 100);
                row.ValueText = resolved.ValueText;
                row.StateText = resolved.StateText;
                row.IsOverridden = resolved.IsOverridden;
                row.CanReset = resolved.CanReset;
                row.ResetToolTip = Services.LocalizationService.Get("Reset_To_Default");
                row.ToolTip = resolved.ToolTip;
            }
            finally
            {
                _isUpdatingUi = wasUpdating;
            }
        }

        private void RefreshSchedulingRow()
        {
            if (DropdownSchedulingPolicy == null) return;
            bool wasUpdating = _isUpdatingUi;
            _isUpdatingUi = true;
            try
            {
                var resolved = Services.ProcessorPolicyDisplayHelper.ResolveModeScheduling(
                    _baseline, Draft.CpuSchedulingPolicy);
                DropdownSchedulingPolicy.SelectedIndex = resolved.SelectedIndex;
                DropdownSchedulingPolicy.StateText = resolved.StateText;
                DropdownSchedulingPolicy.IsOverridden = resolved.IsOverridden;
                DropdownSchedulingPolicy.CanReset = resolved.CanReset;
                DropdownSchedulingPolicy.ResetToolTip = Services.LocalizationService.Get("Reset_To_Default");
                DropdownSchedulingPolicy.ToolTip = resolved.ToolTip;
            }
            finally
            {
                _isUpdatingUi = wasUpdating;
            }
        }

        private async System.Threading.Tasks.Task<bool> ApplyAndTrackProcessorPolicyDraftAsync(MainViewModel vm, bool active)
        {
            bool verified = await vm.ApplyProcessorPolicyDraftAsync(Draft);
            if (verified)
                _processorPolicyAppliedInSession = active;
            return verified;
        }

        private void UpdateProcessorPolicyTitles(bool isHybrid)
        {
            if (RowPCoreMaxFrequency != null)
                RowPCoreMaxFrequency.Title = Services.LocalizationService.Get(isHybrid ? "PCore_Max_Frequency" : "Max_Frequency");
            if (RowPCoreEpp != null)
                RowPCoreEpp.Title = Services.LocalizationService.Get(isHybrid ? "PCore_EPP" : "CPU_EPP");
        }

        private void SyncProcessorPolicyToDraft(MainViewModel vm, bool applyCpuProcessorPolicy)
        {
            Draft.ApplyCpuProcessorPolicy = applyCpuProcessorPolicy;
        }

        private static void ClearProcessorPolicyDraft(ModeTuningConfig target)
        {
            target.ApplyCpuProcessorPolicy = false;
            target.CpuPCoreMaxFrequencyMhz = null;
            target.CpuECoreMaxFrequencyMhz = null;
            target.CpuPCoreEpp = null;
            target.CpuECoreEpp = null;
            target.CpuSchedulingPolicy = null;
        }

        private static void CopyProcessorPolicyFields(ModeTuningConfig source, ModeTuningConfig destination)
        {
            destination.ApplyCpuProcessorPolicy = source.ApplyCpuProcessorPolicy;
            destination.CpuPCoreMaxFrequencyMhz = source.CpuPCoreMaxFrequencyMhz;
            destination.CpuECoreMaxFrequencyMhz = source.CpuECoreMaxFrequencyMhz;
            destination.CpuPCoreEpp = source.CpuPCoreEpp;
            destination.CpuECoreEpp = source.CpuECoreEpp;
            destination.CpuSchedulingPolicy = source.CpuSchedulingPolicy;
        }

        private void HandleFreqDraft(SettingSliderRow? row, double newValue)
        {
            if (_isUpdatingUi || row == null) return;
            int mhz = Services.ProcessorPolicyDisplayHelper.FrequencyFromSlider(row, newValue);
            row.ValueText = Services.ProcessorPolicyDisplayHelper.FormatFrequencyMhz(mhz);
        }

        private void HandleFreqCommitted(
            SettingSliderRow? row,
            ProcessorPolicyControlBaseline? control,
            double newValue,
            Func<int?> getDraft,
            Action<int?> setDraft)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex) || row == null) return;
            int mhz = Services.ProcessorPolicyDisplayHelper.FrequencyFromSlider(row, newValue);
            var resolved = Services.ProcessorPolicyDisplayHelper.ResolveModeSlider(
                control, getDraft(), 0, Services.ProcessorPolicyDisplayHelper.FormatFrequencyMhz);
            setDraft(Services.ProcessorPolicyDisplayHelper.FrequencyOverride(mhz, resolved.StaticBaselineForAutoClear));
            RefreshFrequencyRow(row, control, getDraft());
        }

        private void HandleEppDraft(SettingSliderRow? row, double newValue)
        {
            if (_isUpdatingUi || row == null) return;
            int epp = Math.Clamp((int)Math.Round(newValue), 0, 100);
            row.ValueText = Services.ProcessorPolicyDisplayHelper.FormatEppPercent(epp);
        }

        private void HandleEppCommitted(
            SettingSliderRow? row,
            ProcessorPolicyControlBaseline? control,
            double newValue,
            Func<int?> getDraft,
            Action<int?> setDraft)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex) || row == null) return;
            int epp = Math.Clamp((int)Math.Round(newValue), 0, 100);
            var resolved = Services.ProcessorPolicyDisplayHelper.ResolveModeSlider(
                control, getDraft(), 50, Services.ProcessorPolicyDisplayHelper.FormatEppPercent);
            setDraft(resolved.StaticBaselineForAutoClear == epp ? null : epp);
            RefreshEppRow(row, control, getDraft());
        }

        private void PCoreMaxFreq_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
            HandleFreqDraft(RowPCoreMaxFrequency, e.NewValue);

        private void PCoreMaxFreq_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
            HandleFreqCommitted(RowPCoreMaxFrequency, _baseline?.PCoreMaxFrequencyMhz, e.NewValue,
                () => Draft.CpuPCoreMaxFrequencyMhz, v => Draft.CpuPCoreMaxFrequencyMhz = v);

        private void PCoreMaxFreq_ResetRequested(object? sender, EventArgs e)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex)) return;
            Draft.CpuPCoreMaxFrequencyMhz = null;
            RefreshFrequencyRow(RowPCoreMaxFrequency, _baseline?.PCoreMaxFrequencyMhz, null);
        }

        private void ECoreMaxFreq_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
            HandleFreqDraft(RowECoreMaxFrequency, e.NewValue);

        private void ECoreMaxFreq_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
            HandleFreqCommitted(RowECoreMaxFrequency, _baseline?.ECoreMaxFrequencyMhz, e.NewValue,
                () => Draft.CpuECoreMaxFrequencyMhz, v => Draft.CpuECoreMaxFrequencyMhz = v);

        private void ECoreMaxFreq_ResetRequested(object? sender, EventArgs e)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex)) return;
            Draft.CpuECoreMaxFrequencyMhz = null;
            RefreshFrequencyRow(RowECoreMaxFrequency, _baseline?.ECoreMaxFrequencyMhz, null);
        }

        private void PCoreEpp_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
            HandleEppDraft(RowPCoreEpp, e.NewValue);

        private void PCoreEpp_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
            HandleEppCommitted(RowPCoreEpp, _baseline?.PCoreEpp, e.NewValue,
                () => Draft.CpuPCoreEpp, v => Draft.CpuPCoreEpp = v);

        private void PCoreEpp_ResetRequested(object? sender, EventArgs e)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex)) return;
            Draft.CpuPCoreEpp = null;
            RefreshEppRow(RowPCoreEpp, _baseline?.PCoreEpp, null);
        }

        private void ECoreEpp_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
            HandleEppDraft(RowECoreEpp, e.NewValue);

        private void ECoreEpp_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
            HandleEppCommitted(RowECoreEpp, _baseline?.ECoreEpp, e.NewValue,
                () => Draft.CpuECoreEpp, v => Draft.CpuECoreEpp = v);

        private void ECoreEpp_ResetRequested(object? sender, EventArgs e)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex)) return;
            Draft.CpuECoreEpp = null;
            RefreshEppRow(RowECoreEpp, _baseline?.ECoreEpp, null);
        }

        private void SchedulingPolicyDropdown_Changed(object sender, System.Windows.Controls.SelectionChangedEventArgs e)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex))
                return;
            if (MainViewModel.DropdownIndexToSchedulingPolicy(DropdownSchedulingPolicy.SelectedIndex) is not int selected)
                return;
            var resolved = Services.ProcessorPolicyDisplayHelper.ResolveModeScheduling(_baseline, Draft.CpuSchedulingPolicy);
            Draft.CpuSchedulingPolicy = selected == resolved.InheritedValue ? null : selected;
            RefreshSchedulingRow();
        }

        private void SchedulingPolicy_ResetRequested(object? sender, EventArgs e)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex))
                return;
            Draft.CpuSchedulingPolicy = null;
            RefreshSchedulingRow();
        }

        private void PopulateWindowsPowerModeChoices()
        {
            if (DropdownWindowsPowerMode == null) return;
            bool wasUpdating = _isUpdatingUi;
            _isUpdatingUi = true;
            try
            {
                int selected = DropdownWindowsPowerMode.SelectedIndex;
                DropdownWindowsPowerMode.ItemsSource = new[]
                {
                    Services.LocalizationService.Get("Windows_Power_Efficiency"),
                    Services.LocalizationService.Get("Balanced"),
                    Services.LocalizationService.Get("Windows_Power_Performance")
                };
                if (selected is >= 0 and <= 2)
                    DropdownWindowsPowerMode.SelectedIndex = selected;
            }
            finally
            {
                _isUpdatingUi = wasUpdating;
            }
        }

        private void WindowsPowerModeDropdown_Changed(object sender, System.Windows.Controls.SelectionChangedEventArgs e)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex))
                return;
            int index = DropdownWindowsPowerMode.SelectedIndex;
            if (index is >= 0 and <= 2)
                Draft.WindowsPowerMode = (WindowsPowerMode)index;
        }

        private static byte ModeIndexToByte(int modeIndex) => MainViewModel.ModeIndexToByte(modeIndex);
    }
}
