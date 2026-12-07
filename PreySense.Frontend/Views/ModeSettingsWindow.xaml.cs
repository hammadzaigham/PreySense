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
        private const int DefaultSchedulingPolicy = 5; // Sched_Automatic
        private int _selectedModeIndex = 2; // 0=Eco, 1=Quiet, 2=Balanced, 3=Perf, 4=Turbo
        private bool _isUpdatingUi;
        private readonly Dictionary<int, ModeTuningConfig> _drafts = new();
        private readonly HashSet<int> _explicitUnmodifiedScheduling = new();
        private readonly HashSet<int> _explicitUnmodifiedShortScheduling = new();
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
            DropdownShortSchedulingPolicy.ItemsSource = MainViewModel.SchedulingPolicyOptionKeys;
            DropdownSchedulingPolicy.SelectionChanged += SchedulingPolicyDropdown_Changed;
            DropdownShortSchedulingPolicy.SelectionChanged += ShortSchedulingPolicyDropdown_Changed;
            Services.LocalizationService.Instance.LanguageChanged += OnLanguageChanged;
            Closed += (_, _) =>
            {
                _verificationTimer.Stop();
                if (DataContext is MainViewModel vm)
                    vm.PropertyChanged -= OnTuningVmPropertyChanged;
                DropdownCpuBoost.SelectionChanged -= CpuBoostDropdown_Changed;
                DropdownWindowsPowerMode.SelectionChanged -= WindowsPowerModeDropdown_Changed;
                DropdownSchedulingPolicy.SelectionChanged -= SchedulingPolicyDropdown_Changed;
                DropdownShortSchedulingPolicy.SelectionChanged -= ShortSchedulingPolicyDropdown_Changed;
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
                    await vm.RefreshGpuPowerCapAsync(allowWake: true);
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

            if (DropdownCpuBoost != null)
                DropdownCpuBoost.SelectedIndex = Math.Clamp(Draft.EffectiveCpuBoostMode ?? vm.CpuBoostForModeIndex(_selectedModeIndex), 0, 6);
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
            bool wasApplyProcessorPolicy = Draft.ApplyCpuProcessorPolicy;
            Draft.ApplyCpuBoost = SwitchApplyCpuBoost?.IsChecked == true;
            Draft.ApplyCpuLimits = SwitchApplyCpuLimits?.IsChecked == true;
            Draft.ApplyCpuProcessorPolicy = SwitchApplyCpuProcessorPolicy?.IsChecked == true;
            Draft.ApplyGpuLimits = SwitchApplyGpuLimits?.IsChecked == true;
            Draft.ApplyWindowsPowerMode = SwitchApplyWindowsPowerMode?.IsChecked == true;
            if (!wasApplyProcessorPolicy && Draft.ApplyCpuProcessorPolicy)
                ApplyDefaultSchedulingPoliciesIfUnset();
            UpdateApplyLimitPanels();
            UpdateActionButtonsEnabled();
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
            if (ECoreEppPanel != null)
                ECoreEppPanel.Visibility = isHybrid ? Visibility.Visible : Visibility.Collapsed;
            if (DropdownSchedulingPolicy != null)
                DropdownSchedulingPolicy.Visibility = isHybrid ? Visibility.Visible : Visibility.Collapsed;
            if (ExpanderAdvancedScheduling != null)
                ExpanderAdvancedScheduling.Visibility = isHybrid ? Visibility.Visible : Visibility.Collapsed;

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
            if (RowPCoreEpp != null)
                RowPCoreEpp.IsEnabled = processorPolicyEnabled && CheckPCoreEppUnmodified?.IsChecked != true;
            if (RowECoreEpp != null)
                RowECoreEpp.IsEnabled = processorPolicyEnabled && CheckECoreEppUnmodified?.IsChecked != true;
            if (WindowsPowerModePanel != null)
                WindowsPowerModePanel.IsEnabled = SwitchApplyWindowsPowerMode?.IsChecked == true;
            if (DataContext is not MainViewModel vm || !_drafts.ContainsKey(_selectedModeIndex)) return;
            if (RowGpuPowerCap != null)
                RowGpuPowerCap.IsEnabled = SwitchApplyGpuLimits?.IsChecked == true &&
                    vm.GetGpuPowerLimitAvailability(ModeIndexToByte(_selectedModeIndex), Draft.GpuPowerCapWatts.HasValue) == GpuPowerLimitAvailability.Supported;
        }

        private bool HasActiveProcessorPolicyToRestore(MainViewModel vm) =>
            _processorPolicyAppliedInSession || vm.SavedTuningMode(_selectedModeIndex).ApplyCpuProcessorPolicy;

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
            ClearProcessorPolicyDraft(Draft);
            _explicitUnmodifiedScheduling.Remove(_selectedModeIndex);
            _explicitUnmodifiedShortScheduling.Remove(_selectedModeIndex);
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
                        ClearProcessorPolicyDraft(profile);
                    }
                });
                await vm.ApplyWindowsPowerPolicyAsync(mode);
                await vm.ApplyCpuProcessorPolicyForModeAsync(mode);
                Draft.ApplyCpuLimits = false;
                ClearProcessorPolicyDraft(Draft);
                Draft.ApplyWindowsPowerMode = true;
                Draft.WindowsPowerMode = WindowsPowerPolicy.DefaultFor(mode);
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
                if (!persist && !applyCpuLimits && gpuPowerCapWatts is null && !applyCpuBoost)
                {
                    verified = true;
                    if (vm.ActivePowerMode == mode)
                    {
                        if (applyWindowsPowerMode)
                            verified &= await System.Threading.Tasks.Task.Run(() =>
                                WindowsPowerModeService.Apply(selectedWinPowerMode, vm.IsAcConnected ? PowerSourceKind.Ac : PowerSourceKind.Battery));
                        verified &= await ApplyAndTrackProcessorPolicyDraftAsync(vm, applyCpuProcessorPolicy);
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
                                _processorPolicyAppliedInSession = applyCpuProcessorPolicy;
                        }
                    }
                    else if (verified && vm.ActivePowerMode == mode)
                    {
                        if (applyWindowsPowerMode)
                            verified &= await System.Threading.Tasks.Task.Run(() =>
                                WindowsPowerModeService.Apply(selectedWinPowerMode, vm.IsAcConnected ? PowerSourceKind.Ac : PowerSourceKind.Battery));
                        if (verified)
                            verified &= await ApplyAndTrackProcessorPolicyDraftAsync(vm, applyCpuProcessorPolicy);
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
            if (_isUpdatingUi)
                return;
            int boost = Math.Clamp(DropdownCpuBoost.SelectedIndex, 0, 6);
            Draft.CpuBoostMode = boost;
            Draft.CpuBoost = boost > 0;
        }

        private void OnLanguageChanged(object? sender, EventArgs e)
        {
            PopulateWindowsPowerModeChoices();
            UpdateProcessorPolicyTitles((DataContext as MainViewModel)?.IsHybridCpuTopology ?? true);
        }

        private void LoadProcessorPolicyRows(MainViewModel vm)
        {
            if (SwitchApplyCpuProcessorPolicy != null)
                SwitchApplyCpuProcessorPolicy.IsChecked = Draft.ApplyCpuProcessorPolicy;

            bool sectionEnabled = Draft.ApplyCpuProcessorPolicy;
            LoadEppControl(RowPCoreEpp, CheckPCoreEppUnmodified, Draft.CpuPCoreEpp, sectionEnabled);
            LoadEppControl(RowECoreEpp, CheckECoreEppUnmodified, Draft.CpuECoreEpp, sectionEnabled);

            LoadSchedulingDropdown(
                DropdownSchedulingPolicy,
                Draft.CpuSchedulingPolicy,
                sectionEnabled,
                _explicitUnmodifiedScheduling.Contains(_selectedModeIndex),
                v => Draft.CpuSchedulingPolicy = v);
            LoadSchedulingDropdown(
                DropdownShortSchedulingPolicy,
                Draft.CpuShortSchedulingPolicy,
                sectionEnabled,
                _explicitUnmodifiedShortScheduling.Contains(_selectedModeIndex),
                v => Draft.CpuShortSchedulingPolicy = v);
        }

        private async System.Threading.Tasks.Task<bool> ApplyAndTrackProcessorPolicyDraftAsync(MainViewModel vm, bool applyCpuProcessorPolicy)
        {
            bool verified = await vm.ApplyProcessorPolicyDraftAsync(Draft);
            if (verified)
                _processorPolicyAppliedInSession = applyCpuProcessorPolicy;
            return verified;
        }

        private void ApplyDefaultSchedulingPoliciesIfUnset()
        {
            bool wasUpdating = _isUpdatingUi;
            _isUpdatingUi = true;
            try
            {
                ApplyDefaultSchedulingIfUnset(
                    DropdownSchedulingPolicy,
                    Draft.CpuSchedulingPolicy,
                    _explicitUnmodifiedScheduling.Contains(_selectedModeIndex),
                    v => Draft.CpuSchedulingPolicy = v);
                ApplyDefaultSchedulingIfUnset(
                    DropdownShortSchedulingPolicy,
                    Draft.CpuShortSchedulingPolicy,
                    _explicitUnmodifiedShortScheduling.Contains(_selectedModeIndex),
                    v => Draft.CpuShortSchedulingPolicy = v);
            }
            finally
            {
                _isUpdatingUi = wasUpdating;
            }
        }

        private static void ApplyDefaultSchedulingIfUnset(
            SettingDropdownRow? dropdown,
            int? currentValue,
            bool keepExplicitUnmodified,
            Action<int?> setDraftValue)
        {
            if (keepExplicitUnmodified || currentValue.HasValue)
                return;
            setDraftValue(DefaultSchedulingPolicy);
            if (dropdown != null)
                dropdown.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(DefaultSchedulingPolicy);
        }

        private static void LoadSchedulingDropdown(
            SettingDropdownRow? dropdown,
            int? currentValue,
            bool applyEnabled,
            bool keepExplicitUnmodified,
            Action<int?> setDraftValue)
        {
            int? resolved = keepExplicitUnmodified ? currentValue : (currentValue ?? DefaultSchedulingPolicy);
            if (applyEnabled && !keepExplicitUnmodified && !currentValue.HasValue)
                setDraftValue(resolved);
            if (dropdown != null)
                dropdown.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(resolved);
        }

        private static int? ReadSchedulingDropdownValue(SettingDropdownRow? dropdown)
        {
            if (dropdown is null || dropdown.SelectedIndex < 0)
                return DefaultSchedulingPolicy;
            return MainViewModel.DropdownIndexToSchedulingPolicy(dropdown.SelectedIndex);
        }

        private void UpdateProcessorPolicyTitles(bool isHybrid)
        {
            string pCoreTitle = Services.LocalizationService.Get(isHybrid ? "PCore_EPP" : "CPU_EPP");
            string eCoreTitle = Services.LocalizationService.Get("ECore_EPP");
            string unmodified = Services.LocalizationService.Get("Policy_Unmodified");

            if (RowPCoreEpp != null)
                RowPCoreEpp.Title = pCoreTitle;
            if (CheckPCoreEppUnmodified != null)
                System.Windows.Automation.AutomationProperties.SetName(CheckPCoreEppUnmodified, $"{pCoreTitle} - {unmodified}");
            if (CheckECoreEppUnmodified != null)
                System.Windows.Automation.AutomationProperties.SetName(CheckECoreEppUnmodified, $"{eCoreTitle} - {unmodified}");
        }

        private static void LoadEppControl(SettingSliderRow? sliderRow, System.Windows.Controls.CheckBox? unmodifiedCheck, int? value, bool sectionEnabled)
        {
            bool isUnmodified = !value.HasValue;
            if (unmodifiedCheck != null)
                unmodifiedCheck.IsChecked = isUnmodified;

            if (sliderRow == null)
                return;

            int clamped = Math.Clamp(value ?? 50, 0, 100);
            sliderRow.Value = clamped;
            sliderRow.ValueText = isUnmodified ? "—" : $"{clamped}%";
            sliderRow.IsEnabled = sectionEnabled && !isUnmodified;
        }

        private static int? ReadEppSliderValue(SettingSliderRow? sliderRow, System.Windows.Controls.CheckBox? unmodifiedCheck)
        {
            if (unmodifiedCheck?.IsChecked == true || sliderRow == null)
                return null;
            return Math.Clamp((int)Math.Round(sliderRow.Value), 0, 100);
        }

        private void SyncProcessorPolicyToDraft(MainViewModel vm, bool applyCpuProcessorPolicy)
        {
            Draft.ApplyCpuProcessorPolicy = applyCpuProcessorPolicy;
            Draft.CpuPCoreEpp = ReadEppSliderValue(RowPCoreEpp, CheckPCoreEppUnmodified);
            if (vm.IsHybridCpuTopology)
            {
                Draft.CpuECoreEpp = ReadEppSliderValue(RowECoreEpp, CheckECoreEppUnmodified);
                if (applyCpuProcessorPolicy)
                {
                    Draft.CpuSchedulingPolicy = ReadSchedulingDropdownValue(DropdownSchedulingPolicy);
                    Draft.CpuShortSchedulingPolicy = ReadSchedulingDropdownValue(DropdownShortSchedulingPolicy);
                }
            }
        }

        private static void ClearProcessorPolicyDraft(ModeTuningConfig target)
        {
            target.ApplyCpuProcessorPolicy = false;
            target.CpuPCoreMaxFrequencyMhz = null;
            target.CpuECoreMaxFrequencyMhz = null;
            target.CpuPCoreEpp = null;
            target.CpuECoreEpp = null;
            target.CpuSchedulingPolicy = null;
            target.CpuShortSchedulingPolicy = null;
        }

        private static void CopyProcessorPolicyFields(ModeTuningConfig source, ModeTuningConfig destination)
        {
            destination.ApplyCpuProcessorPolicy = source.ApplyCpuProcessorPolicy;
            destination.CpuPCoreMaxFrequencyMhz = source.CpuPCoreMaxFrequencyMhz;
            destination.CpuECoreMaxFrequencyMhz = source.CpuECoreMaxFrequencyMhz;
            destination.CpuPCoreEpp = source.CpuPCoreEpp;
            destination.CpuECoreEpp = source.CpuECoreEpp;
            destination.CpuSchedulingPolicy = source.CpuSchedulingPolicy;
            destination.CpuShortSchedulingPolicy = source.CpuShortSchedulingPolicy;
        }

        private void HandleEppUnmodifiedChanged(SettingSliderRow? sliderRow, System.Windows.Controls.CheckBox? unmodifiedCheck, Action<int?> setDraftValue)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex) || sliderRow == null || unmodifiedCheck == null)
                return;

            bool isUnmodified = unmodifiedCheck.IsChecked == true;
            if (isUnmodified)
            {
                setDraftValue(null);
                sliderRow.IsEnabled = false;
                sliderRow.ValueText = "—";
            }
            else
            {
                int value = Math.Clamp((int)Math.Round(sliderRow.Value), 0, 100);
                setDraftValue(value);
                sliderRow.IsEnabled = SwitchApplyCpuProcessorPolicy?.IsChecked == true;
                sliderRow.ValueText = $"{value}%";
            }
        }

        private void HandleEppSliderDraft(SettingSliderRow? sliderRow, System.Windows.Controls.CheckBox? unmodifiedCheck, double newValue)
        {
            if (_isUpdatingUi || sliderRow == null || unmodifiedCheck?.IsChecked == true)
                return;

            int value = Math.Clamp((int)Math.Round(newValue), 0, 100);
            sliderRow.ValueText = $"{value}%";
        }

        private void HandleEppSliderCommitted(SettingSliderRow? sliderRow, System.Windows.Controls.CheckBox? unmodifiedCheck, double newValue, Action<int?> setDraftValue)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex) || sliderRow == null || unmodifiedCheck?.IsChecked == true)
                return;

            int value = Math.Clamp((int)Math.Round(newValue), 0, 100);
            setDraftValue(value);
            sliderRow.ValueText = $"{value}%";
        }

        private void PCoreEppUnmodified_Changed(object sender, RoutedEventArgs e) =>
            HandleEppUnmodifiedChanged(RowPCoreEpp, CheckPCoreEppUnmodified, v => Draft.CpuPCoreEpp = v);

        private void ECoreEppUnmodified_Changed(object sender, RoutedEventArgs e) =>
            HandleEppUnmodifiedChanged(RowECoreEpp, CheckECoreEppUnmodified, v => Draft.CpuECoreEpp = v);

        private void PCoreEpp_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
            HandleEppSliderDraft(RowPCoreEpp, CheckPCoreEppUnmodified, e.NewValue);

        private void PCoreEpp_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
            HandleEppSliderCommitted(RowPCoreEpp, CheckPCoreEppUnmodified, e.NewValue, v => Draft.CpuPCoreEpp = v);

        private void ECoreEpp_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
            HandleEppSliderDraft(RowECoreEpp, CheckECoreEppUnmodified, e.NewValue);

        private void ECoreEpp_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
            HandleEppSliderCommitted(RowECoreEpp, CheckECoreEppUnmodified, e.NewValue, v => Draft.CpuECoreEpp = v);

        private void SchedulingPolicyDropdown_Changed(object sender, System.Windows.Controls.SelectionChangedEventArgs e)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex))
                return;
            int? selected = MainViewModel.DropdownIndexToSchedulingPolicy(DropdownSchedulingPolicy.SelectedIndex);
            Draft.CpuSchedulingPolicy = selected;
            if (selected.HasValue)
                _explicitUnmodifiedScheduling.Remove(_selectedModeIndex);
            else
                _explicitUnmodifiedScheduling.Add(_selectedModeIndex);
        }

        private void ShortSchedulingPolicyDropdown_Changed(object sender, System.Windows.Controls.SelectionChangedEventArgs e)
        {
            if (_isUpdatingUi || !_drafts.ContainsKey(_selectedModeIndex))
                return;
            int? selected = MainViewModel.DropdownIndexToSchedulingPolicy(DropdownShortSchedulingPolicy.SelectedIndex);
            Draft.CpuShortSchedulingPolicy = selected;
            if (selected.HasValue)
                _explicitUnmodifiedShortScheduling.Remove(_selectedModeIndex);
            else
                _explicitUnmodifiedShortScheduling.Add(_selectedModeIndex);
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
