using System.Collections.ObjectModel;
using System.IO;
using System.Diagnostics;
using System.Windows.Media;
using PreySense.Core.Configuration;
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
    private const int DefaultSchedulingPolicy = 5; // Sched_Automatic
    private readonly MainViewModel _viewModel;
    private GameProfile _originalProfile;
    private GameProfile _draft;
    private readonly ObservableCollection<string> _runtimeExecutables = new();
    private bool _updatingControls;
    private bool _explicitUnmodifiedScheduling;
    private bool _explicitUnmodifiedShortScheduling;
    private int _previewRevision;
    private bool _launchTargetFollowsPrimary;
    private readonly CancellationTokenSource _artworkLifetime = new();
    internal event Action<ImageSource>? ArtworkRefreshed;

    public bool WasModified { get; private set; }
    public bool WasRemoved { get; private set; }
    public GameProfile CurrentProfile => _originalProfile;

    public GameConfigWindow(MainViewModel viewModel, GameProfile profile)
    {
        _viewModel = viewModel ?? throw new ArgumentNullException(nameof(viewModel));
        _originalProfile = profile ?? throw new ArgumentNullException(nameof(profile));
        _draft = _originalProfile.Copy();

        InitializeComponent();
        Closed += (_, _) =>
        {
            _viewModel.PropertyChanged -= OnViewModelPropertyChanged;
            LocalizationService.Instance.LanguageChanged -= OnLanguageChanged;
            _artworkLifetime.Cancel();
            _artworkLifetime.Dispose();
        };
        PreySense.Frontend.Services.WindowTransition.PrepareModal(this);

        RuntimeExecutablesList.ItemsSource = _runtimeExecutables;
        _runtimeExecutables.CollectionChanged += (_, _) => UpdateRuntimeExecutablesVisibility();
        PerfModeDropdown.ItemsSource = _viewModel.AvailableProfileNames;
        CpuBoostDropdown.ItemsSource = _viewModel.GameCpuBoostNames;
        DropdownSchedulingPolicy.ItemsSource = MainViewModel.SchedulingPolicyOptionKeys;
        DropdownShortSchedulingPolicy.ItemsSource = MainViewModel.SchedulingPolicyOptionKeys;
        LocalizationService.Instance.LanguageChanged += OnLanguageChanged;
        _viewModel.PropertyChanged += OnViewModelPropertyChanged;

        Loaded += async (_, _) =>
        {
            try
            {
                await _viewModel.RefreshGpuPowerCapAsync();
                _updatingControls = true;
                try { UpdateGpuPowerCapControls(); }
                finally { _updatingControls = false; }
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
            InstallDirBox.Text = _draft.InstallDirectory ?? string.Empty;
            UpdateOpenInstallDirButtonState();
            UpdateArtworkPreview();

            // Detection
            ExecutablePathBox.Text = _draft.ExecutablePath ?? string.Empty;
            string primaryExe = GameProfileStore.NormalizeExecutablePath(_draft.ExecutablePath ?? string.Empty);
            _runtimeExecutables.Clear();
            foreach (string exe in _draft.RuntimeExecutables ?? [])
            {
                string normalized = GameProfileStore.NormalizeExecutablePath(exe);
                if (!string.IsNullOrWhiteSpace(normalized) &&
                    !string.Equals(normalized, primaryExe, StringComparison.OrdinalIgnoreCase) &&
                    !_runtimeExecutables.Any(x => string.Equals(x, normalized, StringComparison.OrdinalIgnoreCase)))
                {
                    _runtimeExecutables.Add(normalized);
                }
            }
            UpdateRuntimeExecutablesVisibility();

            // Launching
            string primaryPathText = _draft.ExecutablePath ?? string.Empty;
            string? explicitLaunchTarget = NormalizeLaunchTargetOverride(_draft.LaunchTarget, primaryPathText);
            _launchTargetFollowsPrimary = explicitLaunchTarget is null;
            LaunchTargetBox.Text = explicitLaunchTarget ?? primaryPathText;
            LaunchArgsBox.Text = _draft.LaunchArguments ?? string.Empty;
            WorkingDirBox.Text = _draft.WorkingDirectory ?? string.Empty;
            RunAsAdminSwitch.IsChecked = _draft.RunAsAdministrator;

            CpuBoostSection.Visibility = Visibility.Visible;
            CpuLimitsSection.Visibility = Visibility.Visible;
            CpuSectionsSeparator.Visibility = Visibility.Visible;
            CpuProcessorPolicySection.Visibility = Visibility.Visible;
            CpuProcessorPolicySeparator.Visibility = Visibility.Visible;
            CpuCard.Visibility = Visibility.Visible;
            GpuLimitsSection.Visibility = Visibility.Visible;

            PerfModeDropdown.SelectedItem = _viewModel.IsModeAvailable(_draft.PowerMode) ? _draft.ModeTitle : null;

            CpuBoostSwitch.IsChecked = _draft.ApplyCpuBoost;
            CpuBoostDropdown.SelectedIndex = Math.Clamp(_draft.CpuBoostMode ?? 1, 0, Math.Max(0, _viewModel.GameCpuBoostNames.Count - 1));

            CpuLimitsSwitch.IsChecked = _draft.ApplyCpuLimits;
            Pl1Row.Watts = _draft.CpuPl1Watts;
            Pl2Row.Watts = _draft.CpuPl2Watts;

            TauSlider.Maximum = CpuPowerLimitConfiguration.TauSliderMaximum;
            TauSlider.Value = CpuPowerLimitConfiguration.TauStepIndex(_draft.TauSeconds ?? 0);
            UpdateTauLabel();

            LoadProcessorPolicyControls();

            GpuLimitsSwitch.IsChecked = _draft.ApplyGpuLimits;
            UpdateGpuPowerCapControls();
            FanOverrideSwitch.IsChecked = _draft.ApplyFanOverride;
            FanAutoOption.IsChecked = _draft.FanMode == FanControlMode.Auto;
            FanMaxOption.IsChecked = _draft.FanMode == FanControlMode.Max;
            FanCustomOption.Visibility = _viewModel.SupportsFanCurves
                ? Visibility.Visible : Visibility.Collapsed;
            FanCustomOption.IsChecked = _draft.FanMode == FanControlMode.Custom;

            HideStatus();
        }
        finally
        {
            _updatingControls = false;
        }
    }

    private void OnViewModelPropertyChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (!IsLoaded) return;
        if (e.PropertyName is nameof(MainViewModel.AvailablePowerModes)
            or nameof(MainViewModel.SupportedPowerModes)
            or nameof(MainViewModel.IsAcConnected))
        {
            _updatingControls = true;
            try
            {
                PerfModeDropdown.ItemsSource = _viewModel.AvailableProfileNames;
                PerfModeDropdown.SelectedItem = _viewModel.IsModeAvailable(_draft.PowerMode) ? _draft.ModeTitle : null;
                UpdateGpuPowerCapControls();
            }
            finally { _updatingControls = false; }
        }
        else if (e.PropertyName is nameof(MainViewModel.GpuPowerCapState)
            or nameof(MainViewModel.IsGpuPowerLimitDetecting)
            or nameof(MainViewModel.IsGpuPowerLimitAvailable)
            or nameof(MainViewModel.IsGpuPowerLimitSupported)
            or nameof(MainViewModel.GpuPowerLimitUnavailableTooltip))
        {
            _updatingControls = true;
            try { UpdateGpuPowerCapControls(); }
            finally { _updatingControls = false; }
        }
        else if (e.PropertyName == nameof(MainViewModel.IsIntelEpoConflictDetected))
        {
            UpdateIntelEpoBanner();
        }
    }

    private void UpdateGpuPowerCapControls()
    {
        var gpuState = _viewModel.GpuPowerCapState;
        var availability = _viewModel.GetGpuPowerLimitAvailability(_draft.PowerMode, _draft.GpuPowerCapWatts.HasValue);
        GpuLimitsSection.Visibility = availability == GpuPowerLimitAvailability.Unsupported
            ? Visibility.Collapsed
            : Visibility.Visible;
        GpuLimitsSection.IsEnabled = availability == GpuPowerLimitAvailability.Supported;
        GpuLimitsSection.ToolTip = _viewModel.GetGpuPowerLimitUnavailableTooltip(_draft.PowerMode, _draft.GpuPowerCapWatts.HasValue);
        GpuPowerSlider.Minimum = gpuState?.MinimumWatts ?? 5;
        int? target = _viewModel.GetGameGpuCapTarget(_draft);
        GpuPowerSlider.Maximum = gpuState?.MaximumWatts ?? Math.Max(5, _draft.GpuPowerCapWatts ?? 5);
        GpuPowerSlider.Value = PreySense.Gpu.GpuPowerCap.ClampRequestedWatts(target ?? 5, (int)GpuPowerSlider.Minimum, (int)GpuPowerSlider.Maximum);
        GpuPowerSlider.ValueText = target.HasValue && (gpuState is not null || _draft.GpuPowerCapWatts.HasValue)
            ? $"{GpuPowerSlider.Value:0} W"
            : "—";

        GpuOverrideWarningBanner.Visibility = _viewModel.HasHigherPriorityGpuOverride ? Visibility.Visible : Visibility.Collapsed;
        GpuOverrideWarningText.Text = _viewModel.GpuOverrideWarningText;
    }

    internal void CommitControlsToDraft()
    {

        _draft.Enabled = EnabledSwitch.IsChecked == true;
        _draft.DisplayName = DisplayNameBox.Text?.Trim() ?? string.Empty;
        _draft.CustomArtworkPath = string.IsNullOrWhiteSpace(_draft.CustomArtworkPath) ? null : _draft.CustomArtworkPath.Trim();
        _draft.InstallDirectory = string.IsNullOrWhiteSpace(InstallDirBox.Text) ? null : InstallDirBox.Text.Trim();

        _draft.ExecutablePath = GameProfileStore.NormalizeExecutablePath(ExecutablePathBox.Text ?? string.Empty);
        _draft.RuntimeExecutables = _runtimeExecutables
            .Select(GameProfileStore.NormalizeExecutablePath)
            .Where(s => !string.IsNullOrWhiteSpace(s) &&
                        !string.Equals(s, _draft.ExecutablePath, StringComparison.OrdinalIgnoreCase))
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToList();

        _draft.LaunchTarget = NormalizeLaunchTargetOverride(LaunchTargetBox.Text, ExecutablePathBox.Text);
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
        _draft.CpuPl1Watts = Pl1Row.Watts;
        _draft.CpuPl2Watts = Pl2Row.Watts;
        _draft.TauSeconds = CpuPowerLimitConfiguration.TauSecondsForIndex((int)Math.Round(TauSlider.Value));

        _draft.ApplyCpuProcessorPolicy = CpuProcessorPolicySwitch.IsChecked == true;
        _draft.CpuPCoreEpp = ReadEppSliderValue(RowPCoreEpp, CheckPCoreEppUnmodified);
        if (_viewModel.IsHybridCpuTopology)
        {
            _draft.CpuECoreEpp = ReadEppSliderValue(RowECoreEpp, CheckECoreEppUnmodified);
            if (_draft.ApplyCpuProcessorPolicy)
            {
                _draft.CpuSchedulingPolicy = ReadSchedulingDropdownValue(DropdownSchedulingPolicy);
                _draft.CpuShortSchedulingPolicy = ReadSchedulingDropdownValue(DropdownShortSchedulingPolicy);
            }
        }

        _draft.ApplyGpuLimits = GpuLimitsSwitch.IsChecked == true;
        if (_draft.ApplyGpuLimits && (_viewModel.GpuPowerCapState is not null || _draft.GpuPowerCapWatts.HasValue))
            _draft.GpuPowerCapWatts = PreySense.Gpu.GpuPowerCap.ClampRequestedWatts((int)Math.Round(GpuPowerSlider.Value), (int)GpuPowerSlider.Minimum, (int)GpuPowerSlider.Maximum);
        _draft.ApplyFanOverride = FanOverrideSwitch.IsChecked == true;
        _draft.FanMode = FanMaxOption.IsChecked == true ? FanControlMode.Max
            : FanCustomOption.IsChecked == true ? FanControlMode.Custom
            : FanControlMode.Auto;
    }

    private void UpdateRuntimeExecutablesVisibility()
    {
        if (RuntimeExecutablesList is null) return;
        RuntimeExecutablesList.Visibility = _runtimeExecutables.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    private async void UpdateArtworkPreview()
    {
        int revision = ++_previewRevision;
        var token = _artworkLifetime.Token;
        var profile = _draft.Copy();
        ResetArtworkButton.IsEnabled = !string.IsNullOrWhiteSpace(profile.CustomArtworkPath);
        int decodeWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(ArtworkPreviewCard, 88);
        int iconWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(ArtworkPreviewCard, GameArtworkBitmapCache.IconWidth);
        var gamesConfig = ConfigurationService.Instance.GetCurrent().Games;
        var warmed = GameArtworkBitmapCache.TryGet(profile, gamesConfig, decodeWidth, iconWidth);
        if (warmed is not null)
            ApplyArtworkPreview(profile, warmed);
        try
        {
            var loaded = await Task.Run(async () =>
            {
                using var resolver = new GameArtworkService(imageDecodeValidator: ArtworkDecodeHelper.CanDecode);
                var fallback = GameArtworkBitmapCache.RevalidateWarmArtwork(warmed);
                return await GameArtworkBitmapCache.LoadAsync(resolver, profile, gamesConfig, decodeWidth, iconWidth, token)
                    .ConfigureAwait(false) ?? fallback;
            }, token).ConfigureAwait(false);
            await Dispatcher.InvokeAsync(() =>
            {
                if (!token.IsCancellationRequested && revision == _previewRevision)
                    ApplyArtworkPreview(profile, loaded);
            });
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
        catch (Exception ex)
        {
            AppLogger.Error($"Game Configuration artwork load failed: {ex.GetType().Name}");
        }
    }

    private void ApplyArtworkPreview(GameProfile profile, GameArtworkBitmapCache.Artwork? artwork)
    {
        var preview = new GameCardItem(profile);
        artwork?.Apply(preview);
        ArtworkPreviewCard.DataContext = preview;

        string? path = artwork?.Path;
        bool hasCustom = path is not null && string.Equals(path, profile.CustomArtworkPath, StringComparison.OrdinalIgnoreCase);
        string modeLabel = LocalizationService.Get(hasCustom ? "Custom_Artwork" : "Automatic_Artwork");
        string? sourceText = hasCustom ? Path.GetFileName(path) : DescribeAutomaticArtworkSource(path);
        ArtworkPreviewCard.ToolTip = string.IsNullOrWhiteSpace(sourceText)
            ? modeLabel
            : $"{modeLabel}: {sourceText}";
    }

    private static string? DescribeAutomaticArtworkSource(string? cachedPath)
    {
        if (string.IsNullOrWhiteSpace(cachedPath) || !File.Exists(cachedPath))
            return null;

        if (Path.GetFileNameWithoutExtension(cachedPath).EndsWith("_sgdb_icon", StringComparison.OrdinalIgnoreCase))
            return LocalizationService.Get("SteamGridDB");
        if (string.Equals(Path.GetExtension(cachedPath), ".ico", StringComparison.OrdinalIgnoreCase))
            return LocalizationService.Get("Executable_Icon");

        if (cachedPath.Contains("librarycache", StringComparison.OrdinalIgnoreCase))
            return LocalizationService.Get("Steam");

        string? sgdbKey = ConfigurationService.Instance.GetCurrent().Games?.SteamGridDbApiKey;
        if (!string.IsNullOrWhiteSpace(sgdbKey))
            return LocalizationService.Get("SteamGridDB");

        return LocalizationService.Get("Steam");
    }

    internal static string? NormalizeLaunchTargetOverride(string? launchTargetText, string? executablePathText)
    {
        string? trimmedTarget = string.IsNullOrWhiteSpace(launchTargetText) ? null : launchTargetText.Trim();
        if (trimmedTarget is null)
            return null;

        string trimmedExe = executablePathText?.Trim() ?? string.Empty;
        if (trimmedExe.Length == 0)
            return trimmedTarget;

        if (string.Equals(trimmedTarget, trimmedExe, StringComparison.OrdinalIgnoreCase))
            return null;

        string normalizedTarget = GameProfileStore.NormalizeExecutablePath(trimmedTarget);
        string normalizedExe = GameProfileStore.NormalizeExecutablePath(trimmedExe);
        if (normalizedTarget.Length > 0 && normalizedExe.Length > 0 &&
            string.Equals(normalizedTarget, normalizedExe, StringComparison.OrdinalIgnoreCase))
        {
            return null;
        }

        return trimmedTarget;
    }

    private void UpdateTauLabel()
    {
        if (TauLabel is null) return;
        int seconds = CpuPowerLimitConfiguration.TauSecondsForIndex((int)Math.Round(TauSlider.Value));
        string tau = CpuPowerLimitConfiguration.FormatTauSelection(seconds);
        TauLabel.Text = tau == "Off" ? LocalizationService.Get("Off") : tau;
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

    private void ShowArtworkStatus(string message, bool isWarning = false)
    {
        ArtworkStatusText.SetResourceReference(TextBlock.ForegroundProperty, isWarning ? "WarningTextBrush" : "TextSecondaryBrush");
        ArtworkStatusText.Text = message;
        ArtworkStatusText.Visibility = string.IsNullOrWhiteSpace(message) ? Visibility.Collapsed : Visibility.Visible;
    }

    private void HideArtworkStatus()
    {
        ArtworkStatusText.Text = string.Empty;
        ArtworkStatusText.Visibility = Visibility.Collapsed;
    }

    private async void BrowseArtwork_Click(object sender, RoutedEventArgs e)
    {
        using (Services.AutoHideScope.Enter())
        {
            var picker = new Microsoft.Win32.OpenFileDialog
            {
                Title = LocalizationService.Get("Select_custom_artwork"),
                Filter = LocalizationService.Get("Image_files_filter"),
                CheckFileExists = true
            };
            if (picker.ShowDialog(this) != true) return;
            string path = picker.FileName;
            var token = _artworkLifetime.Token;
            var bitmap = await Task.Run(() => ArtworkDecodeHelper.LoadFrozenBitmap(path, 165, requirePortrait: true));
            if (token.IsCancellationRequested) return;
            if (bitmap is null)
            {
                ShowArtworkStatus(LocalizationService.Get("Artwork_Unavailable"), isWarning: true);
                return;
            }
            _draft.CustomArtworkPath = path;
            HideArtworkStatus();
            UpdateArtworkPreview();
        }
    }

    private void ResetArtwork_Click(object sender, RoutedEventArgs e)
    {
        _draft.CustomArtworkPath = null;
        HideArtworkStatus();
        UpdateArtworkPreview();
    }

    private void BrowseInstallDir_Click(object sender, RoutedEventArgs e)
    {
        using (Services.AutoHideScope.Enter())
        {
            var picker = new Microsoft.Win32.OpenFolderDialog { Title = LocalizationService.Get("Select_install_directory") };
            if (picker.ShowDialog(this) == true && !string.IsNullOrWhiteSpace(picker.FolderName))
                InstallDirBox.Text = picker.FolderName;
        }
    }

    private void BrowseExe_Click(object sender, RoutedEventArgs e)
    {
        using (Services.AutoHideScope.Enter())
        {
            var picker = new Microsoft.Win32.OpenFileDialog
            {
                Title = LocalizationService.Get("Select_primary_game_executable"),
                Filter = LocalizationService.Get("Executable_filter"),
                CheckFileExists = true
            };
            if (picker.ShowDialog(this) != true) return;
            ExecutablePathBox.Text = picker.FileName;
            if (string.IsNullOrWhiteSpace(DisplayNameBox.Text))
                DisplayNameBox.Text = GameMetadataHelper.ExtractDisplayName(picker.FileName);
        }
    }

    private void AddRuntimeExe_Click(object sender, RoutedEventArgs e)
    {
        using (Services.AutoHideScope.Enter())
        {
            var picker = new Microsoft.Win32.OpenFileDialog
            {
                Title = LocalizationService.Get("Select_runtime_executable"),
                Filter = LocalizationService.Get("Executable_filter"),
                CheckFileExists = true
            };
            if (picker.ShowDialog(this) != true) return;
            string path = GameProfileStore.NormalizeExecutablePath(picker.FileName);
            string primaryExe = GameProfileStore.NormalizeExecutablePath(ExecutablePathBox.Text ?? string.Empty);
            if (!string.IsNullOrWhiteSpace(path) &&
                !string.Equals(path, primaryExe, StringComparison.OrdinalIgnoreCase) &&
                !_runtimeExecutables.Any(x => string.Equals(x, path, StringComparison.OrdinalIgnoreCase)))
            {
                _runtimeExecutables.Add(path);
            }
        }
    }

    private void ConfigTab_Changed(object sender, RoutedEventArgs e)
    {
        if (TabGeneralPanel is null || TabPerformancePanel is null) return;
        TabGeneralPanel.Visibility = TabGeneralRadio.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        TabPerformancePanel.Visibility = TabPerformanceRadio.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
    }

    private async void RefreshArtwork_Click(object sender, RoutedEventArgs e)
    {
        if (!RefreshArtworkButton.IsEnabled) return;
        RefreshArtworkButton.IsEnabled = false;
        ShowArtworkStatus(LocalizationService.Get("Artwork_Refreshing"));
        var cancellation = _artworkLifetime.Token;
        int cardDecodeWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(this, GameArtworkBitmapCache.CardWidth);
        try
        {
            var profile = _draft.Copy();
            profile.DisplayName = DisplayNameBox.Text.Trim();
            profile.CustomArtworkPath = null;
            var config = ConfigurationService.Instance.GetCurrent().Games;
            using var artwork = new GameArtworkService(imageDecodeValidator: ArtworkDecodeHelper.CanDecode);
            var result = await Task.Run(async () =>
            {
                bool replacement = false;
                string? path = await artwork.ResolveArtworkAsync(profile, config, cancellation, refresh: true,
                    replacementFound: () => replacement = true);
                bool isIcon = GameArtworkService.IsFallbackIconPath(path);
                var bitmap = path is not null ? GameArtworkBitmapCache.Load(path, cardDecodeWidth, isIcon) : null;
                return (Path: path, Bitmap: bitmap, IsIcon: isIcon, Replacement: replacement);
            }, cancellation);
            if (cancellation.IsCancellationRequested) return;
            if (result.Bitmap is null)
            {
                bool hasArtwork = ArtworkPreviewCard.DataContext is GameCardItem { Artwork: not null }
                    or GameCardItem { AppIcon: not null };
                ShowArtworkStatus(LocalizationService.Get(hasArtwork ? "Artwork_NoReplacement" : "Artwork_Unavailable"), isWarning: true);
                return;
            }
            if (!result.Replacement)
                ShowArtworkStatus(LocalizationService.Get("Artwork_NoReplacement"), isWarning: true);
            else
                HideArtworkStatus();
            _draft.CachedArtworkPath = result.Path;
            _originalProfile.CachedArtworkPath = result.Path;
            _draft.CachedLandscapeArtworkPath = null;
            _originalProfile.CachedLandscapeArtworkPath = null;
            UpdateArtworkPreview();
            if (!result.IsIcon && !GameArtworkService.IsPortraitImageFile(_draft.CustomArtworkPath))
                ArtworkRefreshed?.Invoke(result.Bitmap);
        }
        catch (OperationCanceledException) when (cancellation.IsCancellationRequested) { }
        catch (Exception ex)
        {
            AppLogger.Error($"Game artwork refresh failed: {ex.GetType().Name}");
            bool hasArtwork = ArtworkPreviewCard.DataContext is GameCardItem { Artwork: not null }
                or GameCardItem { AppIcon: not null };
            ShowArtworkStatus(LocalizationService.Get(hasArtwork ? "Artwork_NoReplacement" : "Artwork_Unavailable"), isWarning: true);
        }
        finally
        {
            if (!cancellation.IsCancellationRequested)
                RefreshArtworkButton.IsEnabled = true;
        }
    }

    internal string? ResolveInstallDirectoryPath()
    {
        string? dir = string.IsNullOrWhiteSpace(InstallDirBox.Text) ? null : InstallDirBox.Text.Trim();
        return dir is not null && Directory.Exists(dir) ? dir : null;
    }

    private void UpdateOpenInstallDirButtonState()
    {
        if (OpenGameFolderButton is null) return;
        OpenGameFolderButton.IsEnabled = ResolveInstallDirectoryPath() is not null;
    }

    private void InstallDirBox_TextChanged(object sender, TextChangedEventArgs e)
    {
        UpdateOpenInstallDirButtonState();
    }

    private void OpenGameFolder_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            string? folder = ResolveInstallDirectoryPath();
            if (folder is null)
            {
                ShowStatus(LocalizationService.Get("Game_Folder_Unavailable"));
                return;
            }
            Process.Start(new ProcessStartInfo(folder) { UseShellExecute = true });
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not open game folder: {ex.GetType().Name}");
            ShowStatus(LocalizationService.Get("Game_Folder_Unavailable"));
        }
    }

    private void RemoveRuntimeExe_Click(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { Tag: string path })
            _runtimeExecutables.Remove(path);
    }

    private void ExecutablePathBox_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (_updatingControls || !_launchTargetFollowsPrimary)
            return;

        _updatingControls = true;
        try
        {
            LaunchTargetBox.Text = ExecutablePathBox.Text;
        }
        finally
        {
            _updatingControls = false;
        }
    }

    private void LaunchTargetBox_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (_updatingControls)
            return;

        _launchTargetFollowsPrimary = NormalizeLaunchTargetOverride(LaunchTargetBox.Text, ExecutablePathBox.Text) is null;
    }

    private void BrowseLaunchTarget_Click(object sender, RoutedEventArgs e)
    {
        using (Services.AutoHideScope.Enter())
        {
            var picker = new Microsoft.Win32.OpenFileDialog
            {
                Title = LocalizationService.Get("Select_launch_target"),
                Filter = LocalizationService.Get("Launch_targets_filter"),
                CheckFileExists = true
            };
            if (picker.ShowDialog(this) != true) return;
            LaunchTargetBox.Text = picker.FileName;
        }
    }

    private void BrowseWorkingDir_Click(object sender, RoutedEventArgs e)
    {
        using (Services.AutoHideScope.Enter())
        {
            var picker = new Microsoft.Win32.OpenFolderDialog { Title = LocalizationService.Get("Select_working_directory") };
            if (picker.ShowDialog(this) == true && !string.IsNullOrWhiteSpace(picker.FolderName))
                WorkingDirBox.Text = picker.FolderName;
        }
    }

    private void PerfModeDropdown_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_updatingControls) return;
        if (PerfModeDropdown.SelectedItem is string modeName)
        {
            int idx = Array.IndexOf(ProfileManager.SourceProfileNames, modeName);
            if (idx >= 0)
            {
                _draft.PowerMode = ProfileManager.SourceProfileMode(idx);
                _updatingControls = true;
                try { UpdateGpuPowerCapControls(); }
                finally { _updatingControls = false; }
            }
        }
    }

    private void TauSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        UpdateTauLabel();
    }

    private void GpuPowerSlider_DraftChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_updatingControls) return;
        int watts = PreySense.Gpu.GpuPowerCap.ClampRequestedWatts((int)Math.Round(e.NewValue), (int)GpuPowerSlider.Minimum, (int)GpuPowerSlider.Maximum);
        GpuPowerSlider.ValueText = $"{watts} W";
    }

    private void GpuPowerSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        GpuPowerSlider_DraftChanged(sender, e);
    }

    private void OnLanguageChanged(object? sender, EventArgs e)
    {
        UpdateProcessorPolicyTitles(_viewModel.IsHybridCpuTopology);
    }

    private void LoadProcessorPolicyControls()
    {
        bool isHybrid = _viewModel.IsHybridCpuTopology;
        UpdateProcessorPolicyTitles(isHybrid);
        ECoreEppPanel.Visibility = isHybrid ? Visibility.Visible : Visibility.Collapsed;
        SchedulingPanel.Visibility = isHybrid ? Visibility.Visible : Visibility.Collapsed;

        bool sectionEnabled = _draft.ApplyCpuProcessorPolicy;
        CpuProcessorPolicySwitch.IsChecked = sectionEnabled;
        LoadEppControl(RowPCoreEpp, CheckPCoreEppUnmodified, _draft.CpuPCoreEpp, sectionEnabled);
        LoadEppControl(RowECoreEpp, CheckECoreEppUnmodified, _draft.CpuECoreEpp, sectionEnabled);

        _explicitUnmodifiedScheduling = sectionEnabled && !_draft.CpuSchedulingPolicy.HasValue;
        _explicitUnmodifiedShortScheduling = sectionEnabled && !_draft.CpuShortSchedulingPolicy.HasValue;
        LoadSchedulingDropdown(DropdownSchedulingPolicy, _draft.CpuSchedulingPolicy, _explicitUnmodifiedScheduling);
        LoadSchedulingDropdown(DropdownShortSchedulingPolicy, _draft.CpuShortSchedulingPolicy, _explicitUnmodifiedShortScheduling);
        UpdateIntelEpoBanner();
    }

    private void UpdateProcessorPolicyTitles(bool isHybrid)
    {
        string pCoreTitle = LocalizationService.Get(isHybrid ? "PCore_EPP" : "CPU_EPP");
        string eCoreTitle = LocalizationService.Get("ECore_EPP");
        string unmodified = LocalizationService.Get("Policy_Unmodified");

        RowPCoreEpp.Title = pCoreTitle;
        System.Windows.Automation.AutomationProperties.SetName(CheckPCoreEppUnmodified, $"{pCoreTitle} - {unmodified}");
        System.Windows.Automation.AutomationProperties.SetName(CheckECoreEppUnmodified, $"{eCoreTitle} - {unmodified}");
    }

    private void UpdateIntelEpoBanner()
    {
        if (IntelEpoConflictBanner is null) return;
        IntelEpoConflictBanner.Visibility = _viewModel.IsIntelEpoConflictDetected ? Visibility.Visible : Visibility.Collapsed;
    }

    private static void LoadEppControl(Controls.SettingSliderRow sliderRow, CheckBox unmodifiedCheck, int? value, bool sectionEnabled)
    {
        bool isUnmodified = !value.HasValue;
        unmodifiedCheck.IsChecked = isUnmodified;
        int clamped = Math.Clamp(value ?? 50, 0, 100);
        sliderRow.Value = clamped;
        sliderRow.ValueText = isUnmodified ? "—" : $"{clamped}%";
        sliderRow.IsEnabled = sectionEnabled && !isUnmodified;
    }

    private static int? ReadEppSliderValue(Controls.SettingSliderRow sliderRow, CheckBox unmodifiedCheck)
    {
        if (unmodifiedCheck.IsChecked == true)
            return null;
        return Math.Clamp((int)Math.Round(sliderRow.Value), 0, 100);
    }

    private static void LoadSchedulingDropdown(Controls.SettingDropdownRow dropdown, int? currentValue, bool keepExplicitUnmodified)
    {
        int? resolved = keepExplicitUnmodified ? currentValue : (currentValue ?? DefaultSchedulingPolicy);
        dropdown.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(resolved);
    }

    private static int? ReadSchedulingDropdownValue(Controls.SettingDropdownRow dropdown)
    {
        if (dropdown.SelectedIndex < 0)
            return DefaultSchedulingPolicy;
        return MainViewModel.DropdownIndexToSchedulingPolicy(dropdown.SelectedIndex);
    }

    private void CpuProcessorPolicySwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_updatingControls) return;
        bool enabled = CpuProcessorPolicySwitch.IsChecked == true;
        _draft.ApplyCpuProcessorPolicy = enabled;

        _updatingControls = true;
        try
        {
            if (enabled)
            {
                if (!_explicitUnmodifiedScheduling && !_draft.CpuSchedulingPolicy.HasValue)
                {
                    _draft.CpuSchedulingPolicy = DefaultSchedulingPolicy;
                    DropdownSchedulingPolicy.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(DefaultSchedulingPolicy);
                }
                if (!_explicitUnmodifiedShortScheduling && !_draft.CpuShortSchedulingPolicy.HasValue)
                {
                    _draft.CpuShortSchedulingPolicy = DefaultSchedulingPolicy;
                    DropdownShortSchedulingPolicy.SelectedIndex = MainViewModel.SchedulingPolicyToDropdownIndex(DefaultSchedulingPolicy);
                }
            }

            RowPCoreEpp.IsEnabled = enabled && CheckPCoreEppUnmodified.IsChecked != true;
            RowECoreEpp.IsEnabled = enabled && CheckECoreEppUnmodified.IsChecked != true;
        }
        finally
        {
            _updatingControls = false;
        }
    }

    private void HandleEppUnmodifiedChanged(Controls.SettingSliderRow sliderRow, CheckBox unmodifiedCheck, Action<int?> setDraftValue)
    {
        if (_updatingControls) return;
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
            sliderRow.IsEnabled = CpuProcessorPolicySwitch.IsChecked == true;
            sliderRow.ValueText = $"{value}%";
        }
    }

    private void HandleEppSliderDraft(Controls.SettingSliderRow sliderRow, CheckBox unmodifiedCheck, double newValue)
    {
        if (_updatingControls || unmodifiedCheck.IsChecked == true) return;
        int value = Math.Clamp((int)Math.Round(newValue), 0, 100);
        sliderRow.ValueText = $"{value}%";
    }

    private void HandleEppSliderCommitted(Controls.SettingSliderRow sliderRow, CheckBox unmodifiedCheck, double newValue, Action<int?> setDraftValue)
    {
        if (_updatingControls || unmodifiedCheck.IsChecked == true) return;
        int value = Math.Clamp((int)Math.Round(newValue), 0, 100);
        setDraftValue(value);
        sliderRow.ValueText = $"{value}%";
    }

    private void PCoreEppUnmodified_Changed(object sender, RoutedEventArgs e) =>
        HandleEppUnmodifiedChanged(RowPCoreEpp, CheckPCoreEppUnmodified, v => _draft.CpuPCoreEpp = v);

    private void ECoreEppUnmodified_Changed(object sender, RoutedEventArgs e) =>
        HandleEppUnmodifiedChanged(RowECoreEpp, CheckECoreEppUnmodified, v => _draft.CpuECoreEpp = v);

    private void PCoreEpp_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
        HandleEppSliderDraft(RowPCoreEpp, CheckPCoreEppUnmodified, e.NewValue);

    private void PCoreEpp_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
        HandleEppSliderCommitted(RowPCoreEpp, CheckPCoreEppUnmodified, e.NewValue, v => _draft.CpuPCoreEpp = v);

    private void ECoreEpp_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
        HandleEppSliderDraft(RowECoreEpp, CheckECoreEppUnmodified, e.NewValue);

    private void ECoreEpp_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
        HandleEppSliderCommitted(RowECoreEpp, CheckECoreEppUnmodified, e.NewValue, v => _draft.CpuECoreEpp = v);

    private void SchedulingPolicyDropdown_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_updatingControls) return;
        int? selected = MainViewModel.DropdownIndexToSchedulingPolicy(DropdownSchedulingPolicy.ComboBox.SelectedIndex);
        _draft.CpuSchedulingPolicy = selected;
        _explicitUnmodifiedScheduling = !selected.HasValue;
    }

    private void ShortSchedulingPolicyDropdown_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_updatingControls) return;
        int? selected = MainViewModel.DropdownIndexToSchedulingPolicy(DropdownShortSchedulingPolicy.ComboBox.SelectedIndex);
        _draft.CpuShortSchedulingPolicy = selected;
        _explicitUnmodifiedShortScheduling = !selected.HasValue;
    }

    private void RemoveGame_Click(object sender, RoutedEventArgs e)
    {
        string name = string.IsNullOrWhiteSpace(_originalProfile.DisplayName) ? _originalProfile.ExeName : _originalProfile.DisplayName;
        var confirm = new CustomModalDialog
        {
            Owner = this,
            HeaderSubtitle = LocalizationService.Get("Remove_Game"),
            Message = LocalizationService.Format("Remove_0_from_library", name),
            ConfirmText = LocalizationService.Get("Remove"),
            CancelText = LocalizationService.Get("Cancel"),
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
            ShowStatus(LocalizationService.Get("Display_Name_cannot_be_empty"));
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

    private void CloseWindow_Click(object sender, RoutedEventArgs e)
    {
        Close();
    }
}
