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
    private readonly MainViewModel _viewModel;
    private GameProfile _originalProfile;
    private GameProfile _draft;
    private readonly ObservableCollection<string> _runtimeExecutables = new();
    // Initial slider range changes during InitializeComponent must not edit the saved draft.
    private bool _updatingControls = true;
    private ProcessorPolicyBaselineInfo? _baseline;
    private int _baselineRefreshGeneration;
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
        CpuProcessorPolicySwitch.DataContext = _viewModel;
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
        foreach (string name in MainViewModel.CpuBoostModeNames)
            DropdownCpuBoost.Items.Add(name);
        LocalizationService.Instance.LanguageChanged += OnLanguageChanged;
        _viewModel.PropertyChanged += OnViewModelPropertyChanged;

        if (_viewModel.ProcessorSchemeStore is not null)
            _baseline = _viewModel.ReadProcessorPolicyBaseline();

        Loaded += async (_, _) =>
        {
            try
            {
                if (_viewModel.ProcessorSchemeStore is null)
                {
                    int generation = ++_baselineRefreshGeneration;
                    var baseline = await Task.Run(() => _viewModel.ReadProcessorPolicyBaseline());
                    if (IsLoaded && generation == _baselineRefreshGeneration)
                    {
                        _baseline = baseline;
                        _updatingControls = true;
                        try { LoadProcessorPolicyControls(); }
                        finally { _updatingControls = false; }
                    }
                }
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

            CpuLimitsSection.Visibility = Visibility.Visible;
            CpuProcessorPolicySection.Visibility = Visibility.Visible;
            CpuProcessorPolicySeparator.Visibility = Visibility.Visible;
            CpuCard.Visibility = Visibility.Visible;
            GpuLimitsSection.Visibility = Visibility.Visible;

            PerfModeDropdown.SelectedItem = _viewModel.IsModeAvailable(_draft.PowerMode) ? _draft.ModeTitle : null;

            CpuLimitsSwitch.IsChecked = _draft.ApplyCpuLimits;
            TauSlider.Maximum = CpuPowerLimitConfiguration.TauSliderMaximum;
            SetCpuLimits(_draft.CpuPl1Watts, _draft.CpuPl2Watts, _draft.TauSeconds);
            RefreshInheritedCpuLimits();

            LoadProcessorPolicyControls();

            GpuLimitsSwitch.IsChecked = _draft.ApplyGpuLimits;
            UpdateGpuPowerCapControls();
            FanOverrideSwitch.IsChecked = _draft.ApplyFanOverride;
            FanAutoOption.IsChecked = _draft.FanMode == FanControlMode.Auto;
            FanMaxOption.IsChecked = _draft.FanMode == FanControlMode.Max;
            FanCustomOption.Visibility = _viewModel.SupportsFanCurves || _viewModel.SupportsManualFanBoost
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
        if (!Dispatcher.CheckAccess())
        {
            _ = Dispatcher.BeginInvoke(() => OnViewModelPropertyChanged(sender, e));
            return;
        }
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
        else if (e.PropertyName is nameof(MainViewModel.IntelEpoOverrideStatus)
            or nameof(MainViewModel.IsIntelEpoConflictDetected)
            or nameof(MainViewModel.IsIntelEpoActive)
            or nameof(MainViewModel.CanModifyCpuFrequency))
        {
            UpdateProcessorPolicyEnabledState();
            if (_baseline is null ||
                _baseline.IntelEpoOverrideStatus != _viewModel.IntelEpoOverrideStatus ||
                _baseline.IsIntelEpoActive != _viewModel.IsIntelEpoActive)
            {
                _ = RefreshBaselineAndReloadAsync();
            }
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
    }

    private void SetCpuLimits(int? pl1, int? pl2, int? tau)
    {
        Pl1Row.Watts = pl1;
        Pl2Row.Watts = pl2;
        TauSlider.Value = CpuPowerLimitConfiguration.TauStepIndex(tau ?? 0);
        UpdateTauLabel();
    }

    private void RefreshInheritedCpuLimits()
    {
        if (CpuLimitsSwitch.IsChecked == true) return;
        int index = MainViewModel.ModeByteToIndex(_draft.PowerMode);
        var inherited = MainViewModel.InheritedCpuLimits(ResolveSelectedModeProfile(), _viewModel.FactoryTuningMode(index));
        SetCpuLimits(inherited.Pl1, inherited.Pl2, inherited.Tau);
    }

    private void CpuLimitsSwitch_Unchecked(object sender, RoutedEventArgs e)
    {
        if (!_updatingControls) RefreshInheritedCpuLimits();
    }

    private void GpuLimitsSwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_updatingControls) return;
        bool enabled = GpuLimitsSwitch.IsChecked == true;
        if (enabled)
            _draft.GpuPowerCapWatts = _viewModel.GetGameGpuCapTarget(_draft);
        _draft.ApplyGpuLimits = enabled;
        _updatingControls = true;
        try { UpdateGpuPowerCapControls(); }
        finally { _updatingControls = false; }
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
        GpuPowerSlider.Maximum = gpuState?.MaximumWatts ?? Math.Max(5, target ?? 5);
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

        _draft.ApplyCpuLimits = CpuLimitsSwitch.IsChecked == true;
        if (_draft.ApplyCpuLimits)
        {
            _draft.CpuPl1Watts = Pl1Row.Watts;
            _draft.CpuPl2Watts = Pl2Row.Watts;
            _draft.TauSeconds = CpuPowerLimitConfiguration.TauSecondsForIndex((int)Math.Round(TauSlider.Value));
        }

        _draft.ApplyCpuBoost = CpuBoostSwitch.IsChecked == true;
        _draft.ApplyCpuProcessorPolicy = CpuProcessorPolicySwitch.IsChecked == true;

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
        var gamesConfig = ConfigurationService.Instance.GetArtworkSettings();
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

        string? sgdbKey = ConfigurationService.Instance.GetArtworkSettings().SteamGridDbApiKey;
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
            var config = ConfigurationService.Instance.GetArtworkSettings();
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
                try
                {
                    RefreshInheritedCpuLimits();
                    LoadProcessorPolicyControls();
                    UpdateGpuPowerCapControls();
                }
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
        if (_draft.ApplyGpuLimits) _draft.GpuPowerCapWatts = watts;
    }

    private void GpuPowerSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        GpuPowerSlider_DraftChanged(sender, e);
    }

    private void OnLanguageChanged(object? sender, EventArgs e)
    {
        _updatingControls = true;
        try { LoadProcessorPolicyControls(); }
        finally { _updatingControls = false; }
    }

    private async Task RefreshBaselineAndReloadAsync()
    {
        int generation = ++_baselineRefreshGeneration;
        var baseline = _viewModel.ProcessorSchemeStore is not null
            ? _viewModel.ReadProcessorPolicyBaseline()
            : await Task.Run(() => _viewModel.ReadProcessorPolicyBaseline());
        if (!IsLoaded || generation != _baselineRefreshGeneration) return;
        _baseline = baseline;
        _updatingControls = true;
        try { LoadProcessorPolicyControls(); }
        finally { _updatingControls = false; }
    }

    private ModeTuningConfig ResolveSelectedModeProfile() =>
        _viewModel.SavedTuningMode(MainViewModel.ModeByteToIndex(_draft.PowerMode));

    private void UpdateProcessorPolicyEnabledState()
    {
        bool isHybrid = _viewModel.IsHybridCpuTopology;
        bool canModifyCpuFrequency = _viewModel.CanModifyCpuFrequency;
        CpuProcessorPolicySwitch.IsEnabled = canModifyCpuFrequency;
        CpuProcessorPolicyPanel.IsEnabled = canModifyCpuFrequency;
        RowPCoreMaxFrequency.IsEnabled = canModifyCpuFrequency;
        RowECoreMaxFrequency.IsEnabled = canModifyCpuFrequency && isHybrid;
    }

    private void LoadProcessorPolicyControls()
    {
        bool isHybrid = _viewModel.IsHybridCpuTopology;
        UpdateProcessorPolicyTitles(isHybrid);
        RowECoreMaxFrequency.Visibility = isHybrid ? Visibility.Visible : Visibility.Collapsed;

        UpdateProcessorPolicyEnabledState();
        CpuProcessorPolicySwitch.IsChecked = _draft.ApplyCpuProcessorPolicy;
        CpuBoostSwitch.IsChecked = _draft.ApplyCpuBoost;
        var modeProfile = ResolveSelectedModeProfile();
        RefreshBoostControl(modeProfile);
        RefreshFrequencyRow(
            RowPCoreMaxFrequency,
            _baseline?.PCoreMaxFrequencyMhz,
            modeProfile,
            modeProfile.CpuPCoreMaxFrequencyMhz,
            _draft.CpuPCoreMaxFrequencyMhz);
        RefreshFrequencyRow(
            RowECoreMaxFrequency,
            _baseline?.ECoreMaxFrequencyMhz,
            modeProfile,
            modeProfile.CpuECoreMaxFrequencyMhz,
            _draft.CpuECoreMaxFrequencyMhz);
    }

    private void RefreshBoostControl(ModeTuningConfig modeProfile)
    {
        bool wasUpdating = _updatingControls;
        _updatingControls = true;
        try
        {
            var resolved = ProcessorPolicyDisplayHelper.ResolveGameBoost(
                _baseline?.BoostMode,
                modeProfile,
                _draft.ApplyCpuBoost,
                _draft.CpuBoostMode);
            DropdownCpuBoost.SelectedIndex = resolved.SelectedIndex;
            DropdownCpuBoost.StateText = resolved.StateText;
            DropdownCpuBoost.IsOverridden = resolved.IsOverridden;
            DropdownCpuBoost.CanReset = resolved.CanReset;
            DropdownCpuBoost.ResetToolTip = LocalizationService.Get("Reset_To_Default");
            DropdownCpuBoost.ToolTip = resolved.ToolTip;
        }
        finally
        {
            _updatingControls = wasUpdating;
        }
    }

    private void CpuBoostSwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_updatingControls) return;
        _draft.ApplyCpuBoost = CpuBoostSwitch.IsChecked == true;
        RefreshBoostControl(ResolveSelectedModeProfile());
    }

    private void CpuBoostDropdown_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_updatingControls) return;
        int boost = DropdownCpuBoost.SelectedIndex;
        if (boost < 0 || boost > 6) return;
        var modeProfile = ResolveSelectedModeProfile();
        var resolved = ProcessorPolicyDisplayHelper.ResolveGameBoost(
            _baseline?.BoostMode, modeProfile, _draft.ApplyCpuBoost, _draft.CpuBoostMode);
        _draft.CpuBoostMode = boost == resolved.InheritedValue ? null : boost;
        RefreshBoostControl(modeProfile);
    }

    private void CpuBoost_ResetRequested(object? sender, EventArgs e)
    {
        if (_updatingControls) return;
        _draft.CpuBoostMode = null;
        RefreshBoostControl(ResolveSelectedModeProfile());
    }

    private void UpdateProcessorPolicyTitles(bool isHybrid)
    {
        RowPCoreMaxFrequency.Title = LocalizationService.Get(isHybrid ? "PCore_Max_Frequency" : "Max_Frequency");
    }

    private void RefreshFrequencyRow(
        Controls.SettingSliderRow row,
        ProcessorPolicyControlBaseline? control,
        ModeTuningConfig modeProfile,
        int? modeValue,
        int? gameValue)
    {
        bool wasUpdating = _updatingControls;
        _updatingControls = true;
        try
        {
            var resolved = ProcessorPolicyDisplayHelper.ResolveGameSlider(
                control, modeProfile, modeValue, gameValue, 0,
                ProcessorPolicyDisplayHelper.FormatFrequencyMhz);
            ProcessorPolicyDisplayHelper.ApplyFrequencyDisplay(row, control, resolved);
        }
        finally
        {
            _updatingControls = wasUpdating;
        }
    }

    private void CpuProcessorPolicySwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_updatingControls) return;
        _draft.ApplyCpuBoost = CpuBoostSwitch.IsChecked == true;
        _draft.ApplyCpuProcessorPolicy = CpuProcessorPolicySwitch.IsChecked == true;
    }

    private void HandleFreqDraft(Controls.SettingSliderRow row, double newValue)
    {
        if (_updatingControls) return;
        int mhz = ProcessorPolicyDisplayHelper.FrequencyFromSlider(row, newValue);
        row.ValueText = ProcessorPolicyDisplayHelper.FormatFrequencyMhz(mhz);
    }

    private void HandleFreqCommitted(
        Controls.SettingSliderRow row,
        ProcessorPolicyControlBaseline? control,
        int? modeValue,
        double newValue,
        Func<int?> getDraft,
        Action<int?> setDraft)
    {
        if (_updatingControls) return;
        int mhz = ProcessorPolicyDisplayHelper.FrequencyFromSlider(row, newValue);
        var modeProfile = ResolveSelectedModeProfile();
        var resolved = ProcessorPolicyDisplayHelper.ResolveGameSlider(
            control, modeProfile, modeValue, getDraft(), 0,
            ProcessorPolicyDisplayHelper.FormatFrequencyMhz);
        setDraft(ProcessorPolicyDisplayHelper.FrequencyOverride(mhz, resolved.StaticBaselineForAutoClear));
        RefreshFrequencyRow(row, control, modeProfile, modeValue, getDraft());
    }

    private void PCoreMaxFreq_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
        HandleFreqDraft(RowPCoreMaxFrequency, e.NewValue);

    private void PCoreMaxFreq_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        var modeProfile = ResolveSelectedModeProfile();
        HandleFreqCommitted(RowPCoreMaxFrequency, _baseline?.PCoreMaxFrequencyMhz, modeProfile.CpuPCoreMaxFrequencyMhz,
            e.NewValue, () => _draft.CpuPCoreMaxFrequencyMhz, v => _draft.CpuPCoreMaxFrequencyMhz = v);
    }

    private void ECoreMaxFreq_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
        HandleFreqDraft(RowECoreMaxFrequency, e.NewValue);

    private void ECoreMaxFreq_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        var modeProfile = ResolveSelectedModeProfile();
        HandleFreqCommitted(RowECoreMaxFrequency, _baseline?.ECoreMaxFrequencyMhz, modeProfile.CpuECoreMaxFrequencyMhz,
            e.NewValue, () => _draft.CpuECoreMaxFrequencyMhz, v => _draft.CpuECoreMaxFrequencyMhz = v);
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
