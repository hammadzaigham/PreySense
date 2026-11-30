using System.Collections.ObjectModel;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using PreySense.Core.Driver;
using PreySense.Core.Games;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Frontend.Views;

public partial class GameConfigWindow : Window
{
    private readonly MainViewModel _viewModel;
    private GameProfile _originalProfile;
    private GameProfile _draft;
    private readonly ObservableCollection<string> _runtimeExecutables = new();
    private bool _updatingControls;

    public bool WasModified { get; private set; }
    public bool WasRemoved { get; private set; }
    public GameProfile CurrentProfile => _originalProfile;

    public GameConfigWindow(MainViewModel viewModel, GameProfile profile)
    {
        _viewModel = viewModel ?? throw new ArgumentNullException(nameof(viewModel));
        _originalProfile = profile ?? throw new ArgumentNullException(nameof(profile));
        _draft = _originalProfile.Copy();

        InitializeComponent();

        MaxHeight = Math.Max(480, SystemParameters.WorkArea.Height - 48);
        RuntimeExecutablesList.ItemsSource = _runtimeExecutables;
        PerfModeDropdown.ItemsSource = _viewModel.GameModeNames;
        CpuBoostDropdown.ItemsSource = _viewModel.GameCpuBoostNames;

        Loaded += async (_, _) =>
        {
            try
            {
                await _viewModel.RefreshGpuPowerCapAsync();
                LoadDraftIntoControls();
            }
            catch (Exception ex)
            {
                AppLogger.Error($"GameConfigWindow_Loaded: {ex}");
            }
        };

        LoadDraftIntoControls();
    }

    private void LoadDraftIntoControls()
    {
        _updatingControls = true;
        try
        {
            ConfigTitleBar.Subtitle = string.IsNullOrWhiteSpace(_draft.DisplayName) ? _draft.ExeName : _draft.DisplayName;

            // General
            EnabledSwitch.IsChecked = _draft.Enabled;
            DisplayNameBox.Text = _draft.DisplayName ?? string.Empty;
            CustomArtworkBox.Text = _draft.CustomArtworkPath ?? string.Empty;
            InstallDirBox.Text = _draft.InstallDirectory ?? string.Empty;
            UpdateArtworkPreview();

            // Detection
            ExecutablePathBox.Text = _draft.ExecutablePath ?? string.Empty;
            _runtimeExecutables.Clear();
            foreach (string exe in _draft.RuntimeExecutables ?? [])
            {
                if (!string.IsNullOrWhiteSpace(exe))
                    _runtimeExecutables.Add(exe);
            }

            // Launching
            LaunchTargetBox.Text = _draft.LaunchTarget ?? string.Empty;
            LaunchArgsBox.Text = _draft.LaunchArguments ?? string.Empty;
            WorkingDirBox.Text = _draft.WorkingDirectory ?? string.Empty;
            RunAsAdminSwitch.IsChecked = _draft.RunAsAdministrator;

            // Performance visibility based on global feature flags
            CpuBoostSection.Visibility = _viewModel.EnableCpuBoostTuningControl ? Visibility.Visible : Visibility.Collapsed;
            CpuLimitsSection.Visibility = _viewModel.EnableCpuPowerLimitControl ? Visibility.Visible : Visibility.Collapsed;
            GpuLimitsSection.Visibility = _viewModel.EnableGpuPowerLimitControl ? Visibility.Visible : Visibility.Collapsed;

            PerfModeDropdown.SelectedItem = _draft.ModeTitle;

            CpuBoostSwitch.IsChecked = _draft.ApplyCpuBoost;
            CpuBoostDropdown.SelectedIndex = Math.Clamp(_draft.CpuBoostMode ?? 1, 0, Math.Max(0, _viewModel.GameCpuBoostNames.Count - 1));

            CpuLimitsSwitch.IsChecked = _draft.ApplyCpuLimits;
            Pl1Row.Value = _draft.CpuPl1Watts ?? double.NaN;
            Pl2Row.Value = _draft.CpuPl2Watts ?? double.NaN;

            TauSlider.Maximum = CpuPowerLimitConfiguration.TauSliderMaximum;
            TauSlider.Value = CpuPowerLimitConfiguration.TauStepIndex(_draft.TauSeconds ?? 0);
            UpdateTauLabel();

            GpuLimitsSwitch.IsChecked = _draft.ApplyGpuLimits;
            var gpuState = _viewModel.GpuPowerCapState;
            GpuLimitsSection.IsEnabled = gpuState is not null || _draft.GpuPowerCapWatts.HasValue;
            GpuPowerSlider.Minimum = gpuState?.MinimumWatts ?? 5;
            int? target = _viewModel.GetGameGpuCapTarget(_draft);
            GpuPowerSlider.Maximum = gpuState?.MaximumWatts ?? Math.Max(5, _draft.GpuPowerCapWatts ?? 5);
            GpuPowerSlider.Value = MainViewModel.SnapToFiveWatts(target ?? 5, (int)GpuPowerSlider.Minimum, (int)GpuPowerSlider.Maximum);
            GpuPowerSlider.ValueText = target.HasValue && (gpuState is not null || _draft.GpuPowerCapWatts.HasValue)
                ? $"{GpuPowerSlider.Value:0} W"
                : "—";

            GpuOverrideWarningBanner.Visibility = _viewModel.HasHigherPriorityGpuOverride ? Visibility.Visible : Visibility.Collapsed;
            GpuOverrideWarningText.Text = _viewModel.GpuOverrideWarningText;

            // Fan settings
            FanSettingsSwitch.IsChecked = _draft.ApplyFanSettings;
            FanModeDropdown.SelectedIndex = Math.Clamp((int)_draft.FanMode, 0, 2);
            ManualCpuFanSlider.Value = Math.Clamp(_draft.ManualCpuFanPercent, 0, 100);
            ManualCpuFanSlider.ValueText = $"{ManualCpuFanSlider.Value:0}%";
            ManualGpuFanSlider.Value = Math.Clamp(_draft.ManualGpuFanPercent, 0, 100);
            ManualGpuFanSlider.ValueText = $"{ManualGpuFanSlider.Value:0}%";
            UpdateManualFanVisibility();

            HideStatus();
        }
        finally
        {
            _updatingControls = false;
        }
    }

    private void CommitControlsToDraft()
    {
        Pl1Row.CommitText();
        Pl2Row.CommitText();

        _draft.Enabled = EnabledSwitch.IsChecked == true;
        _draft.DisplayName = DisplayNameBox.Text?.Trim() ?? string.Empty;
        _draft.CustomArtworkPath = string.IsNullOrWhiteSpace(CustomArtworkBox.Text) ? null : CustomArtworkBox.Text.Trim();
        _draft.InstallDirectory = string.IsNullOrWhiteSpace(InstallDirBox.Text) ? null : InstallDirBox.Text.Trim();

        _draft.ExecutablePath = GameProfileStore.NormalizeExecutablePath(ExecutablePathBox.Text ?? string.Empty);
        _draft.RuntimeExecutables = _runtimeExecutables
            .Where(s => !string.IsNullOrWhiteSpace(s))
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToList();

        _draft.LaunchTarget = string.IsNullOrWhiteSpace(LaunchTargetBox.Text) ? null : LaunchTargetBox.Text.Trim();
        _draft.LaunchArguments = string.IsNullOrWhiteSpace(LaunchArgsBox.Text) ? null : LaunchArgsBox.Text.Trim();
        _draft.WorkingDirectory = string.IsNullOrWhiteSpace(WorkingDirBox.Text) ? null : WorkingDirBox.Text.Trim();
        _draft.RunAsAdministrator = RunAsAdminSwitch.IsChecked == true;

        if (PerfModeDropdown.SelectedItem is string modeName)
        {
            int idx = Array.IndexOf(ProfileManager.SourceProfileNames, modeName);
            if (idx >= 0) _draft.PowerMode = ProfileManager.SourceProfileMode(idx);
        }

        _draft.ApplyCpuBoost = CpuBoostSwitch.IsChecked == true;
        _draft.CpuBoostMode = CpuBoostDropdown.SelectedIndex >= 0 ? CpuBoostDropdown.SelectedIndex : 1;

        _draft.ApplyCpuLimits = CpuLimitsSwitch.IsChecked == true;
        _draft.CpuPl1Watts = double.IsFinite(Pl1Row.Value) ? (int)Math.Round(Pl1Row.Value) : null;
        _draft.CpuPl2Watts = double.IsFinite(Pl2Row.Value) ? (int)Math.Round(Pl2Row.Value) : null;
        _draft.TauSeconds = CpuPowerLimitConfiguration.TauSecondsForIndex((int)Math.Round(TauSlider.Value));

        _draft.ApplyGpuLimits = GpuLimitsSwitch.IsChecked == true;
        if (_draft.ApplyGpuLimits && (_viewModel.GpuPowerCapState is not null || _draft.GpuPowerCapWatts.HasValue))
            _draft.GpuPowerCapWatts = MainViewModel.SnapToFiveWatts(GpuPowerSlider.Value, (int)GpuPowerSlider.Minimum, (int)GpuPowerSlider.Maximum);

        _draft.ApplyFanSettings = FanSettingsSwitch.IsChecked == true;
        _draft.FanMode = (byte)Math.Clamp(FanModeDropdown.SelectedIndex, 0, 2);
        _draft.ManualCpuFanPercent = (int)Math.Round(ManualCpuFanSlider.Value);
        _draft.ManualGpuFanPercent = (int)Math.Round(ManualGpuFanSlider.Value);
    }

    private void UpdateArtworkPreview()
    {
        string? path = CustomArtworkBox.Text?.Trim();
        if (string.IsNullOrWhiteSpace(path))
            path = _draft.CachedArtworkPath;

        var bitmap = ArtworkDecodeHelper.LoadFrozenBitmap(path, decodeWidth: 160);
        ArtworkPreviewImage.Source = bitmap;
        ArtworkPlaceholderIcon.Visibility = bitmap is null ? Visibility.Visible : Visibility.Collapsed;
    }

    private void UpdateTauLabel()
    {
        if (TauLabel is null) return;
        int seconds = CpuPowerLimitConfiguration.TauSecondsForIndex((int)Math.Round(TauSlider.Value));
        string tau = CpuPowerLimitConfiguration.FormatTauSelection(seconds);
        TauLabel.Text = tau == "Off" ? LocalizationService.Translate(tau) : tau;
    }

    private void UpdateManualFanVisibility()
    {
        bool isManual = FanModeDropdown.SelectedIndex == 2;
        ManualFanSlidersPanel.IsEnabled = isManual;
        ManualFanSlidersPanel.Opacity = isManual ? 1.0 : 0.45;
    }

    private void ShowStatus(string message)
    {
        ConfigStatusText.Text = message;
        ConfigStatusText.Visibility = string.IsNullOrWhiteSpace(message) ? Visibility.Collapsed : Visibility.Visible;
    }

    private void HideStatus()
    {
        ConfigStatusText.Text = string.Empty;
        ConfigStatusText.Visibility = Visibility.Collapsed;
    }

    private void BrowseArtwork_Click(object sender, RoutedEventArgs e)
    {
        bool prev = App.SuppressAutoHide;
        App.SuppressAutoHide = true;
        try
        {
            var picker = new Microsoft.Win32.OpenFileDialog
            {
                Title = "Select custom artwork",
                Filter = "Image Files (*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.ico)|*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.ico",
                CheckFileExists = true
            };
            if (picker.ShowDialog(this) != true) return;
            CustomArtworkBox.Text = picker.FileName;
            _draft.CustomArtworkPath = picker.FileName;
            UpdateArtworkPreview();
        }
        finally { App.SuppressAutoHide = prev; }
    }

    private void ResetArtwork_Click(object sender, RoutedEventArgs e)
    {
        CustomArtworkBox.Text = string.Empty;
        _draft.CustomArtworkPath = null;
        UpdateArtworkPreview();
    }

    private void BrowseInstallDir_Click(object sender, RoutedEventArgs e)
    {
        var picker = new Microsoft.Win32.OpenFolderDialog { Title = "Select install directory" };
        if (picker.ShowDialog(this) == true && !string.IsNullOrWhiteSpace(picker.FolderName))
            InstallDirBox.Text = picker.FolderName;
    }

    private void BrowseExe_Click(object sender, RoutedEventArgs e)
    {
        bool prev = App.SuppressAutoHide;
        App.SuppressAutoHide = true;
        try
        {
            var picker = new Microsoft.Win32.OpenFileDialog
            {
                Title = "Select primary game executable",
                Filter = "Executable (*.exe)|*.exe",
                CheckFileExists = true
            };
            if (picker.ShowDialog(this) != true) return;
            ExecutablePathBox.Text = picker.FileName;
            if (string.IsNullOrWhiteSpace(DisplayNameBox.Text))
                DisplayNameBox.Text = GameMetadataHelper.ExtractDisplayName(picker.FileName);
            if (string.IsNullOrWhiteSpace(WorkingDirBox.Text))
                WorkingDirBox.Text = GameMetadataHelper.GetWorkingDirectory(picker.FileName) ?? string.Empty;
        }
        finally { App.SuppressAutoHide = prev; }
    }

    private void AddRuntimeExe_Click(object sender, RoutedEventArgs e)
    {
        bool prev = App.SuppressAutoHide;
        App.SuppressAutoHide = true;
        try
        {
            var picker = new Microsoft.Win32.OpenFileDialog
            {
                Title = "Select runtime executable",
                Filter = "Executable (*.exe)|*.exe",
                CheckFileExists = true
            };
            if (picker.ShowDialog(this) != true) return;
            string path = GameProfileStore.NormalizeExecutablePath(picker.FileName);
            if (!string.IsNullOrWhiteSpace(path) &&
                !_runtimeExecutables.Any(x => string.Equals(x, path, StringComparison.OrdinalIgnoreCase)))
            {
                _runtimeExecutables.Add(path);
            }
        }
        finally { App.SuppressAutoHide = prev; }
    }

    private void RemoveRuntimeExe_Click(object sender, RoutedEventArgs e)
    {
        if (RuntimeExecutablesList.SelectedItem is string selected)
            _runtimeExecutables.Remove(selected);
    }

    private void RuntimeExecutablesList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        RemoveRuntimeExeButton.IsEnabled = RuntimeExecutablesList.SelectedItem is string;
    }

    private void BrowseLaunchTarget_Click(object sender, RoutedEventArgs e)
    {
        bool prev = App.SuppressAutoHide;
        App.SuppressAutoHide = true;
        try
        {
            var picker = new Microsoft.Win32.OpenFileDialog
            {
                Title = "Select launch target",
                Filter = "Launch Targets (*.exe;*.lnk;*.url;*.bat;*.cmd)|*.exe;*.lnk;*.url;*.bat;*.cmd|All Files (*.*)|*.*",
                CheckFileExists = true
            };
            if (picker.ShowDialog(this) != true) return;
            LaunchTargetBox.Text = picker.FileName;
        }
        finally { App.SuppressAutoHide = prev; }
    }

    private void BrowseWorkingDir_Click(object sender, RoutedEventArgs e)
    {
        var picker = new Microsoft.Win32.OpenFolderDialog { Title = "Select working directory" };
        if (picker.ShowDialog(this) == true && !string.IsNullOrWhiteSpace(picker.FolderName))
            WorkingDirBox.Text = picker.FolderName;
    }

    private void PerfModeDropdown_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_updatingControls) return;
        if (PerfModeDropdown.SelectedItem is string modeName)
        {
            int idx = Array.IndexOf(ProfileManager.SourceProfileNames, modeName);
            if (idx >= 0) _draft.PowerMode = ProfileManager.SourceProfileMode(idx);
        }
    }

    private void TauSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        UpdateTauLabel();
    }

    private void GpuPowerSlider_DraftChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_updatingControls) return;
        int watts = MainViewModel.SnapToFiveWatts(e.NewValue, (int)GpuPowerSlider.Minimum, (int)GpuPowerSlider.Maximum);
        GpuPowerSlider.ValueText = $"{watts} W";
    }

    private void GpuPowerSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        GpuPowerSlider_DraftChanged(sender, e);
    }

    private void FanModeDropdown_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        UpdateManualFanVisibility();
    }

    private void ManualCpuFanSlider_Changed(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (!_updatingControls)
            ManualCpuFanSlider.ValueText = $"{Math.Round(e.NewValue):0}%";
    }

    private void ManualGpuFanSlider_Changed(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (!_updatingControls)
            ManualGpuFanSlider.ValueText = $"{Math.Round(e.NewValue):0}%";
    }

    private void RestoreSaved_Click(object sender, RoutedEventArgs e)
    {
        _draft = _originalProfile.Copy();
        LoadDraftIntoControls();
    }

    private void ClearPerformance_Click(object sender, RoutedEventArgs e)
    {
        _draft.ApplyCpuBoost = false;
        _draft.CpuBoostMode = null;
        _draft.ApplyCpuLimits = false;
        _draft.CpuPl1Watts = null;
        _draft.CpuPl2Watts = null;
        _draft.TauSeconds = null;
        _draft.ApplyGpuLimits = false;
        _draft.GpuPowerCapWatts = null;
        _draft.ApplyFanSettings = false;
        _draft.FanMode = 0;
        _draft.ManualCpuFanPercent = 0;
        _draft.ManualGpuFanPercent = 0;
        LoadDraftIntoControls();
    }

    private void RemoveGame_Click(object sender, RoutedEventArgs e)
    {
        string name = string.IsNullOrWhiteSpace(_originalProfile.DisplayName) ? _originalProfile.ExeName : _originalProfile.DisplayName;
        var confirm = new CustomModalDialog
        {
            Owner = this,
            HeaderSubtitle = "Remove Game",
            Message = $"Remove '{name}' from your PreySense game library?",
            ConfirmText = "Remove",
            CancelText = "Cancel",
            ShowCancelButton = true
        };
        if (confirm.ShowDialog() != true)
            return;

        _viewModel.RemoveGameProfile(_originalProfile);
        WasRemoved = true;
        Close();
    }

    private void Save_Click(object sender, RoutedEventArgs e)
    {
        CommitControlsToDraft();
        if (string.IsNullOrWhiteSpace(_draft.DisplayName))
        {
            ShowStatus("Display Name cannot be empty.");
            return;
        }

        if (!_viewModel.SaveEditedGameProfile(_originalProfile, _draft, out string error))
        {
            ShowStatus(error);
            return;
        }

        int idx = _viewModel.GameProfiles.IndexOf(_viewModel.SelectedGameProfile!);
        if (idx >= 0)
            _originalProfile = _viewModel.GameProfiles[idx];
        WasModified = true;
        HideStatus();
        Close();
    }

    private void Launch_Click(object sender, RoutedEventArgs e)
    {
        CommitControlsToDraft();
        var result = new GameLauncher().Launch(_draft);
        if (!result.Success && !result.WasCancelled)
            ShowStatus(result.ErrorMessage ?? "Failed to launch game.");
        else
            HideStatus();
    }

    private void CloseWindow_Click(object sender, RoutedEventArgs e)
    {
        Close();
    }
}
