using System.ComponentModel;
using System.Collections.Specialized;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using PreySense.Core.Games;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;
using Change = PreySense.Frontend.ViewModels.MainViewModel.QuickTuningChange;

namespace PreySense.Frontend.Views;

public partial class QuickGamingWindow : Window
{
    private readonly MainViewModel _viewModel;
    private readonly GameLauncher _launcher = new();
    private readonly GameArtworkService _artworkService = new(imageDecodeValidator: ArtworkDecodeHelper.CanDecode);
    private readonly CancellationTokenSource _artworkLifetime = new();
    private readonly GameCardArtworkLoader _artworkLoader;
    private readonly UiDebouncer _gpuDebouncer = new(TimeSpan.FromMilliseconds(180));
    private readonly long _generation;
    private readonly bool _isTuning;
    private bool _refreshing;
    private bool _busy;
    private bool _savedProfileEnabled;
    private bool _closed;
    private bool _isDismissing;
    private bool _allowImmediateClose;
    private int? _pendingGpuWatts;
    private int _gpuApplyGeneration;
    private ProcessorPolicyBaselineInfo? _baseline;
    private int _baselineRefreshGeneration;
    private string? _statusKey;
    private object[] _statusArguments = [];
    private GameCardItem? _lastFailedCard;
    private GameCardItem[] _allCards = [];


    internal bool ShouldRestoreFocus { get; set; }
    internal bool SuppressFocusRestore { get; set; }
    internal event Action? DismissStarted;

    internal QuickGamingWindow(MainViewModel viewModel, Action? openGames = null)
    {
        _viewModel = viewModel;
        _ = openGames;
        _artworkLoader = new GameCardArtworkLoader(_artworkService);
        InitializeComponent();
        CpuProcessorPolicySwitch.DataContext = _viewModel;
        _isTuning = viewModel.TryGetQuickTuningSession(out _generation, out var profile) && profile is not null;

        if (_isTuning)
        {
            var activeProfile = profile!;
            Width = MinWidth = 440;
            Height = double.NaN;
            SizeToContent = SizeToContent.Height;
            Launcher.Visibility = Visibility.Collapsed;
            Tuning.Visibility = Visibility.Visible;
            ActiveTitle.Text = new GameCardItem(activeProfile).DisplayName;
            _savedProfileEnabled = viewModel.GameProfiles.FirstOrDefault(game => game.Id == activeProfile.Id)?.Enabled ?? activeProfile.Enabled;
            ProfileEnabledSwitch.IsChecked = _savedProfileEnabled;
            UpdateProfileControls();
            Pl1Row.WattsCommitted += CpuLimitsChanged;
            Pl2Row.WattsCommitted += CpuLimitsChanged;
            foreach (string name in MainViewModel.CpuBoostModeNames)
                DropdownCpuBoost.Items.Add(name);
            if (_viewModel.ProcessorSchemeStore is not null)
                _baseline = _viewModel.ReadProcessorPolicyBaseline();
            _viewModel.QuickTuningSessionChanged += SessionChanged;
            _viewModel.PropertyChanged += OnTuningVmPropertyChanged;
            RefreshTuning();
            Loaded += async (_, _) =>
            {
                if (TuningControls.IsEnabled)
                    ModeRow.MoveFocus(new TraversalRequest(FocusNavigationDirection.First));
                else
                    ProfileEnabledSwitch.Focus();
                if (_viewModel.ProcessorSchemeStore is null)
                {
                    var baseline = await Task.Run(() => _viewModel.ReadProcessorPolicyBaseline());
                    if (!_closed)
                    {
                        _baseline = baseline;
                        RefreshTuning();
                    }
                }
                if (_viewModel.GpuPowerCapState is null)
                {
                    await _viewModel.RefreshGpuPowerCapAsync(allowWake: true);
                    if (!_closed)
                        RefreshTuning();
                }
                if (_closed)
                    return;
                int decodeWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(ActiveArtworkCard, ActiveArtworkCard.Width);
                int iconWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(ActiveArtworkCard, 32);
                var tuningCard = new GameCardItem(activeProfile);
                ActiveArtworkCard.DataContext = tuningCard;
                var gamesConfig = Core.Configuration.ConfigurationService.Instance.GetArtworkSettings();
                var snapshot = activeProfile.Copy();
                var token = _artworkLifetime.Token;
                var warmed = GameArtworkBitmapCache.TryGet(snapshot, gamesConfig, decodeWidth, iconWidth);
                warmed?.Apply(tuningCard);
                try
                {
                    var result = await Task.Run(async () =>
                    {
                        var fallback = GameArtworkBitmapCache.RevalidateWarmArtwork(warmed);
                        return await GameArtworkBitmapCache.LoadAsync(_artworkService, snapshot,
                            gamesConfig, decodeWidth, iconWidth, token).ConfigureAwait(false) ?? fallback;
                    }, token);
                    await Dispatcher.InvokeAsync(() =>
                    {
                        if (token.IsCancellationRequested) return;
                        if (result is { } artwork) artwork.Apply(tuningCard);
                        else tuningCard.ClearArtwork();
                    });
                }
                catch (OperationCanceledException) when (token.IsCancellationRequested) { }
                catch (Exception ex)
                {
                    AppLogger.Error($"Game Tuning artwork load failed: {ex.GetType().Name}");
                }
            };
        }
        else
        {
            _viewModel.GameProfiles.CollectionChanged += GameProfiles_CollectionChanged;
            _viewModel.GameFavoriteChanged += OnGameFavoriteChanged;
            _viewModel.GameLastPlayedChanged += RefreshLastPlayedOrder;
            RebuildLauncherCards();
            InitializeLauncherController();
        }

        UpdateLanguage();
        LocalizationService.Instance.LanguageChanged += LanguageChanged;
    }

    internal bool IsCurrentGameWindow(IntPtr hwnd) =>
        _isTuning && GetWindowThreadProcessId(hwnd, out uint pid) != 0 &&
        _viewModel.IsQuickTuningSessionProcess(_generation, (int)pid);

    internal void FocusSearchOnOpen()
    {
        if (_closed || _isTuning || _allCards.Length == 0 || !SearchBox.IsEnabled)
            return;

        _ = Dispatcher.BeginInvoke(System.Windows.Threading.DispatcherPriority.Input, () =>
        {
            if (_closed || _isTuning || _allCards.Length == 0 || !SearchBox.IsEnabled)
                return;
            SearchBox.Focus();
            SearchBox.CaretIndex = SearchBox.Text.Length;
        });
    }

    protected override void OnPreviewKeyDown(KeyEventArgs e)
    {
        base.OnPreviewKeyDown(e);
        if (!_isTuning && !e.Handled && e.Key == Key.Down && SearchBox.IsKeyboardFocused && GameRows.Items.Count > 0)
        {
            DashboardNavigationFocus.NotifyControllerNavigation();
            FocusCardButton(0, 0);
            e.Handled = true;
            return;
        }

        if (!_isTuning && !e.Handled && e.Key == Key.F && Keyboard.Modifiers == ModifierKeys.Control)
        {
            if (SearchBox.IsEnabled)
            {
                SearchBox.Focus();
                SearchBox.SelectAll();
            }
            e.Handled = true;
            return;
        }

        if (e.Key == Key.Escape && !e.Handled &&
            !MainWindow.HasOpenPopup() &&
            Keyboard.FocusedElement is not ComboBox { IsDropDownOpen: true })
        {
            e.Handled = true;
            Close();
        }
    }

    protected override void OnClosed(EventArgs e)
    {
        _closed = true;
        _artworkLifetime.Cancel();
        _artworkLifetime.Dispose();
        _artworkLoader.Dispose();
        _artworkService.Dispose();
        WindowTransition.Cancel(this);
        _gpuDebouncer.Dispose();
        if (_controllerTimer is { } controllerTimer)
        {
            controllerTimer.Stop();
            controllerTimer.Tick -= ReadController;
        }
        LocalizationService.Instance.LanguageChanged -= LanguageChanged;
        if (_isTuning)
        {
            _viewModel.PropertyChanged -= OnTuningVmPropertyChanged;
            _viewModel.QuickTuningSessionChanged -= SessionChanged;
            ActiveArtworkCard.DataContext = null;
        }
        else
        {
            _viewModel.GameProfiles.CollectionChanged -= GameProfiles_CollectionChanged;
            _viewModel.GameFavoriteChanged -= OnGameFavoriteChanged;
            _viewModel.GameLastPlayedChanged -= RefreshLastPlayedOrder;
        }
        GameRows.ItemsSource = null;
        _allCards = [];
        DataContext = null;
        base.OnClosed(e);
    }

    internal void CloseImmediately(bool suppressFocusRestore = false)
    {
        if (_closed) return;
        if (suppressFocusRestore)
        {
            SuppressFocusRestore = true;
            ShouldRestoreFocus = false;
        }
        _allowImmediateClose = true;
        WindowTransition.Cancel(this);
        Close();
    }

    protected override void OnClosing(CancelEventArgs e)
    {
        base.OnClosing(e);
        if (e.Cancel) return;

        if (!_isDismissing && _pendingGpuWatts.HasValue && _viewModel.IsQuickTuningSessionCurrent(_generation))
            _ = Apply(new());

        if (_allowImmediateClose || !SystemParameters.ClientAreaAnimation || !IsVisible)
        {
            if (!_isDismissing)
            {
                var immediateHwnd = new System.Windows.Interop.WindowInteropHelper(this).Handle;
                ShouldRestoreFocus = !SuppressFocusRestore && immediateHwnd != IntPtr.Zero && GetForegroundWindow() == immediateHwnd;
            }
            Topmost = false;
            _allowImmediateClose = true;
            return;
        }

        e.Cancel = true;
        if (_isDismissing)
            return;

        _isDismissing = true;
        var hwnd = new System.Windows.Interop.WindowInteropHelper(this).Handle;
        ShouldRestoreFocus = !SuppressFocusRestore && hwnd != IntPtr.Zero && GetForegroundWindow() == hwnd;
        Topmost = false;
        DismissStarted?.Invoke();

        WindowTransition.PlayExit(
            this,
            shouldCommit: () => !_closed && _isDismissing,
            commitHide: () =>
            {
                if (_closed) return;
                _allowImmediateClose = true;
                Close();
            });
    }

    private void LanguageChanged(object? sender, EventArgs e) => UpdateLanguage();

    private void UpdateLanguage()
    {
        string titleKey = _isTuning ? "Game_Tuning" : "Game_Launcher";
        Title = LocalizationService.WindowTitle(titleKey);
        QuickTitleBar.Title = LocalizationService.Get(titleKey);
        if (_isTuning)
        {
            UpdateProcessorPolicyTitles(_viewModel.IsHybridCpuTopology);
            UpdateProfileControls();
            RefreshTuning();
        }
        if (_statusKey is not null)
            Status.Text = LocalizationService.Format(_statusKey, _statusArguments);
    }

    private void SearchChanged(object sender, TextChangedEventArgs e)
    {
        if (RetryButton is not null)
        {
            RetryButton.Visibility = Visibility.Collapsed;
            UpdateStatusBarVisibility();
        }
        _lastFailedCard = null;
        if (GameRows is not null)
            RefreshLibrary();
    }

    private void GameProfiles_CollectionChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        if (!Dispatcher.CheckAccess())
        {
            _ = Dispatcher.BeginInvoke(RebuildLauncherCards);
            return;
        }
        RebuildLauncherCards();
    }

    private void RebuildLauncherCards()
    {
        _allCards = GameCardItem.OrderBy(
            _viewModel.GameProfiles.Select(profile => new GameCardItem(profile)),
            GameLibrarySort.LastPlayed).ToArray();
        RefreshLibrary();
    }

    private void RefreshLastPlayedOrder()
    {
        if (_closed) return;
        if (!Dispatcher.CheckAccess())
        {
            _ = Dispatcher.BeginInvoke(RefreshLastPlayedOrder);
            return;
        }

        var sorted = GameCardItem.OrderBy(_allCards, GameLibrarySort.LastPlayed).ToArray();
        if (_allCards.SequenceEqual(sorted))
            return;

        var focused = Keyboard.FocusedElement as FrameworkElement;
        var focusedCard = focused?.DataContext as GameCardItem;
        bool favorite = focused is Button &&
            System.Windows.Automation.AutomationProperties.GetAutomationId(focused).StartsWith("QuickGaming.Favorite.", StringComparison.Ordinal);
        _allCards = sorted;
        RefreshLibrary();
        if (focusedCard is null || !IsActive)
            return;

        for (int row = 0; row < GameRows.Items.Count; row++)
        {
            int column = Array.IndexOf((GameCardItem[])GameRows.Items[row], focusedCard);
            if (column >= 0)
            {
                FocusCardButton(row, column, favorite);
                return;
            }
        }
    }

    private void OnGameFavoriteChanged(GameProfile profile)
    {
        if (_allCards.FirstOrDefault(card => card.Profile.Id == profile.Id) is not { } changed)
            return;

        var focused = Keyboard.FocusedElement as Button;
        var focusedCard = focused?.DataContext as GameCardItem;
        bool favoriteButton = focused is not null &&
            System.Windows.Automation.AutomationProperties.GetAutomationId(focused).StartsWith("QuickGaming.Favorite.", StringComparison.Ordinal);
        changed.RefreshFavorite();
        RefreshLibrary();
        if (focusedCard is null || !IsActive)
            return;

        for (int row = 0; row < GameRows.Items.Count; row++)
        {
            int column = Array.IndexOf((GameCardItem[])GameRows.Items[row], focusedCard);
            if (column < 0)
                continue;
            FocusCardButton(row, column, favoriteButton);
            break;
        }
    }

    private void ToggleFavorite_Click(object sender, RoutedEventArgs e)
    {
        e.Handled = true;
        if (sender is FrameworkElement { DataContext: GameCardItem card })
            ToggleFavorite(card);
    }

    private void ToggleFavorite(GameCardItem card)
    {
        if (!_viewModel.TryToggleGameFavorite(card.Profile))
            ShowStatus("Could_not_save_game_favorite");
    }

    private void RefreshLibrary()
    {
        bool hasGames = _allCards.Length > 0;
        SearchBox.IsEnabled = hasGames;
        if (!hasGames && !string.IsNullOrEmpty(SearchBox.Text))
        {
            SearchBox.Clear();
            return;
        }

        string query = hasGames ? SearchBox.Text.Trim() : string.Empty;
        IEnumerable<GameCardItem> filtered = string.IsNullOrEmpty(query)
            ? _allCards
            : _allCards.Where(card => CultureInfo.CurrentUICulture.CompareInfo.IndexOf(card.DisplayName, query, CompareOptions.IgnoreCase) >= 0);
        var cards = filtered.Chunk(3).ToArray();
        LauncherViewport.SetRowCount(cards.Length);
        GameRows.ItemsSource = cards;
        GameRows.Visibility = cards.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
        EmptyLibraryPanel.Visibility = hasGames ? Visibility.Collapsed : Visibility.Visible;
        EmptyText.Visibility = hasGames && cards.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    private void ArtworkLoaded(object sender, RoutedEventArgs e) => _artworkLoader.Track(sender, e);
    private void ArtworkUnloaded(object sender, RoutedEventArgs e) => _artworkLoader.Untrack(sender, e);
    private void ArtworkDataChanged(object sender, DependencyPropertyChangedEventArgs e) => _artworkLoader.Recycle(sender, e);
    private void ArtworkVisibilityChanged(object sender, DependencyPropertyChangedEventArgs e) => _artworkLoader.VisibilityChanged(sender, e);

    private void AddGame_Click(object sender, RoutedEventArgs e)
    {
        using var scope = AutoHideScope.Enter();
        var picker = new Microsoft.Win32.OpenFileDialog
        {
            Title = LocalizationService.Get("Select_a_game_executable"),
            Filter = LocalizationService.Get("Executable_filter"),
            CheckFileExists = true
        };
        if (picker.ShowDialog(this) != true)
            return;
        if (_viewModel.AddGameProfilePath(picker.FileName) is null)
            ShowStatus("Settings_Save_Failed");
    }

    private void ImportMenuButton_Click(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement anchor && Resources["LibraryImportMenu"] is ContextMenu menu)
        {
            menu.PlacementTarget = anchor;
            menu.Placement = System.Windows.Controls.Primitives.PlacementMode.Bottom;
            menu.IsOpen = true;
        }
    }

    private void ScanFolder_Click(object sender, RoutedEventArgs e) =>
        RunDiscoveryDialog(GameDiscoveryMode.FolderScan, store: null);

    private void ImportSteam_Click(object sender, RoutedEventArgs e) => ImportStore(GameStorePlatform.Steam);

    private void ImportEpic_Click(object sender, RoutedEventArgs e) => ImportStore(GameStorePlatform.Epic);

    private void ImportGog_Click(object sender, RoutedEventArgs e) => ImportStore(GameStorePlatform.Gog);

    private void ImportXbox_Click(object sender, RoutedEventArgs e) => ImportStore(GameStorePlatform.Xbox);

    private void ImportStores_Click(object sender, RoutedEventArgs e) => ImportStore(null);

    private void ImportStore(GameStorePlatform? store) =>
        RunDiscoveryDialog(GameDiscoveryMode.StoreImport, store);

    private void RunDiscoveryDialog(GameDiscoveryMode mode, GameStorePlatform? store)
    {
        using var scope = AutoHideScope.Enter();
        var dialog = new GameDiscoveryDialog(mode, _viewModel, store) { Owner = this };
        if (dialog.ShowDialog() == true && dialog.SelectedProfiles.Count > 0 &&
            _viewModel.AddDiscoveredGameProfiles(dialog.SelectedProfiles) is null)
            ShowStatus("Settings_Save_Failed");
    }

    private void LaunchGame(object sender, RoutedEventArgs e)
    {
        if (sender is not FrameworkElement { DataContext: GameCardItem card })
            return;
        TryLaunchCard(card);
    }

    private void ConfigureGame(object sender, RoutedEventArgs e)
    {
        if (sender is not FrameworkElement { DataContext: GameCardItem card })
            return;

        var scope = AutoHideScope.Enter();
        var configWindow = new GameConfigWindow(_viewModel, card.Profile)
        {
            Owner = this
        };
        configWindow.ArtworkRefreshed += card.SetArtwork;
        configWindow.Closed += (_, _) =>
        {
            configWindow.ArtworkRefreshed -= card.SetArtwork;
            scope.Dispose();
        };
        configWindow.Show();
    }

    private void RetryLaunch(object sender, RoutedEventArgs e)
    {
        if (_lastFailedCard is { } card)
            TryLaunchCard(card);
    }

    private bool _isLaunching;

    private void TryLaunchCard(GameCardItem card)
    {
        if (_isLaunching)
            return;
        _isLaunching = true;
        try
        {
            using var scope = AutoHideScope.Enter();
            var result = _launcher.Launch(card.Profile);
            if (result.Success)
            {
                _lastFailedCard = null;
                RetryButton.Visibility = Visibility.Collapsed;
                UpdateStatusBarVisibility();
                _ = _viewModel.NotifyGameLaunchedAsync(card.Profile, result);
                if (!_closed)
                    Close();
            }
            else
            {
                _lastFailedCard = card;
                RetryButton.Visibility = Visibility.Visible;
                ShowStatus(result.WasCancelled ? "Game_Launch_Cancelled" : "Could_not_launch_0", card.DisplayName);
            }
        }
        finally
        {
            _isLaunching = false;
        }
    }

    private void SessionChanged()
    {
        if (!Dispatcher.CheckAccess())
        {
            _ = Dispatcher.BeginInvoke(SessionChanged);
            return;
        }
        if (!_closed && !_viewModel.IsQuickTuningSessionCurrent(_generation))
            Close();
    }

    private void OnTuningVmPropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (_closed || !_isTuning) return;
        if (e.PropertyName is nameof(MainViewModel.AvailablePowerModes)
            or nameof(MainViewModel.SupportedPowerModes)
            or nameof(MainViewModel.IsAcConnected)
            or nameof(MainViewModel.GpuPowerCapState)
            or nameof(MainViewModel.IsGpuPowerLimitDetecting)
            or nameof(MainViewModel.IsGpuPowerLimitAvailable)
            or nameof(MainViewModel.IsGpuPowerLimitSupported)
            or nameof(MainViewModel.GpuPowerLimitUnavailableTooltip)
            or nameof(MainViewModel.IsIntelEpoConflictDetected)
            or nameof(MainViewModel.IsIntelEpoActive)
            or nameof(MainViewModel.CanModifyCpuFrequency)
            or nameof(MainViewModel.IntelEpoOverrideStatus))
        {
            if (e.PropertyName is nameof(MainViewModel.IsIntelEpoConflictDetected)
                or nameof(MainViewModel.IsIntelEpoActive)
                or nameof(MainViewModel.CanModifyCpuFrequency)
                or nameof(MainViewModel.IntelEpoOverrideStatus))
            {
                if (Dispatcher.CheckAccess())
                {
                    UpdateProcessorPolicyEnabledState();
                    if (_baseline is null ||
                        _baseline.IntelEpoOverrideStatus != _viewModel.IntelEpoOverrideStatus ||
                        _baseline.IsIntelEpoActive != _viewModel.IsIntelEpoActive)
                    {
                        _ = RefreshBaselineAndTuningAsync();
                    }
                }
                else
                {
                    _ = Dispatcher.BeginInvoke(() =>
                    {
                        if (_closed) return;
                        UpdateProcessorPolicyEnabledState();
                        if (_baseline is null ||
                            _baseline.IntelEpoOverrideStatus != _viewModel.IntelEpoOverrideStatus ||
                            _baseline.IsIntelEpoActive != _viewModel.IsIntelEpoActive)
                        {
                            _ = RefreshBaselineAndTuningAsync();
                        }
                    });
                }
            }
            else if (Dispatcher.CheckAccess())
                RefreshTuning();
            else
                _ = Dispatcher.BeginInvoke(RefreshTuning);
        }
    }

    private async Task RefreshBaselineAndTuningAsync()
    {
        int generation = ++_baselineRefreshGeneration;
        var baseline = _viewModel.ProcessorSchemeStore is not null
            ? _viewModel.ReadProcessorPolicyBaseline()
            : await Task.Run(() => _viewModel.ReadProcessorPolicyBaseline());
        if (_closed || generation != _baselineRefreshGeneration) return;
        _baseline = baseline;
        if (Dispatcher.CheckAccess())
            RefreshTuning();
        else
            _ = Dispatcher.BeginInvoke(RefreshTuning);
    }

    private void RefreshTuning()
    {
        var state = _viewModel.GetQuickTuningState(_generation);
        if (state is null)
            return;

        _refreshing = true;
        try
        {
            ModeRow.ItemsSource = _viewModel.AvailableProfileNames.Select(LocalizationService.Get).ToArray();
            ModeRow.SelectedIndex = _viewModel.AvailableProfileIndex(state.PowerMode);

            bool canCpuLimits = _viewModel.CanQuickTuneCpuLimits &&
                state.CpuPl1Watts >= Pl1Row.Minimum && state.CpuPl2Watts >= Pl2Row.Minimum;
            CpuLimitsSection.Visibility = VisibilityFor(canCpuLimits);
            CpuLimitsSwitch.IsChecked = state.ApplyCpuLimits;
            Pl1Row.Watts = state.CpuPl1Watts;
            Pl2Row.Watts = state.CpuPl2Watts;

            var availability = _viewModel.GetGpuPowerLimitAvailability(state.PowerMode, state.GpuPowerLimitWatts.HasValue);
            var range = _viewModel.GetQuickTuningGpuRange();
            bool showGpu = availability != GpuPowerLimitAvailability.Unsupported && _viewModel.IsHardwareTuningEnabled;
            bool canGpu = availability == GpuPowerLimitAvailability.Supported && range.HasValue &&
                state.GpuPowerLimitWatts.HasValue && _viewModel.CanQuickTuneGpuPower(_generation);
            GpuLimitsSection.Visibility = VisibilityFor(showGpu);
            GpuLimitsSection.IsEnabled = canGpu;
            GpuLimitsSection.ToolTip = canGpu ? null : _viewModel.GetGpuPowerLimitUnavailableTooltip(state.PowerMode, state.GpuPowerLimitWatts.HasValue);
            GpuLimitsSwitch.IsChecked = state.ApplyGpuLimits;
            if (range is { } limits && state.GpuPowerLimitWatts is int rawWatts)
            {
                int watts = PreySense.Gpu.GpuPowerCap.ClampRequestedWatts(rawWatts, limits.Minimum, limits.Maximum);
                if (limits.Maximum > GpuRow.Maximum)
                {
                    GpuRow.Maximum = limits.Maximum;
                    GpuRow.Minimum = limits.Minimum;
                }
                else
                {
                    GpuRow.Minimum = limits.Minimum;
                    GpuRow.Maximum = limits.Maximum;
                }
                GpuRow.Value = watts;
                GpuRow.ValueText = $"{watts} W";
            }

            FanOverrideSwitch.IsChecked = state.ApplyFanOverride;
            FanAutoOption.IsChecked = state.FanMode == FanControlMode.Auto;
            FanMaxOption.IsChecked = state.FanMode == FanControlMode.Max;
            var fanProfile = _viewModel.LoadFanProfile(state.PowerMode);
            FanCustomOption.Visibility = VisibilityFor(_viewModel.SupportsCustomFanModeFor(state.PowerMode, fanProfile));
            FanCustomOption.IsChecked = state.FanMode == FanControlMode.Custom;

            LoadProcessorPolicyControls(state);
        }
        finally
        {
            _refreshing = false;
        }
    }

    private static Visibility VisibilityFor(bool show) => show ? Visibility.Visible : Visibility.Collapsed;

    private async void ModeChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_refreshing || _busy || _closed || !_isTuning)
            return;
        if (ModeRow.SelectedIndex >= 0)
            await Apply(new(PowerMode: _viewModel.AvailableProfileMode(ModeRow.SelectedIndex)));
    }

    private async void CpuLimitsSwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_refreshing || _busy || _closed || !_isTuning)
            return;
        await Apply(new(ApplyCpuLimits: CpuLimitsSwitch.IsChecked == true));
    }

    private async void CpuLimitsChanged(object? sender, EventArgs e)
    {
        if (_refreshing || _busy || _closed || !_isTuning || CpuLimitsSwitch.IsChecked != true)
            return;
        int? pl1 = Pl1Row.Watts;
        int? pl2 = Pl2Row.Watts;
        await Apply(new(ApplyCpuLimits: true, CpuPl1Watts: pl1, CpuPl2Watts: pl2));
    }

    private async void GpuLimitsSwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_refreshing || _busy || _closed || !_isTuning)
            return;
        bool enable = GpuLimitsSwitch.IsChecked == true;
        if (!enable)
        {
            _pendingGpuWatts = null;
            _gpuDebouncer.Cancel();
        }
        await Apply(new(ApplyGpuLimits: enable));
    }

    private void GpuDraftChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_refreshing || _closed || !_isTuning || ProfileEnabledSwitch.IsChecked != true || GpuLimitsSwitch.IsChecked != true)
            return;
        int watts = PreySense.Gpu.GpuPowerCap.ClampRequestedWatts((int)Math.Round(e.NewValue), (int)GpuRow.Minimum, (int)GpuRow.Maximum);
        GpuRow.ValueText = $"{watts} W";
        _pendingGpuWatts = watts;
        UpdateProfileControls();
    }

    private void GpuChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_refreshing || _closed || !_isTuning || ProfileEnabledSwitch.IsChecked != true || GpuLimitsSwitch.IsChecked != true)
            return;
        GpuDraftChanged(sender, e);
        int applyGeneration = ++_gpuApplyGeneration;
        if (_busy)
            return;
        _gpuDebouncer.Debounce(async () =>
        {
            if (applyGeneration != _gpuApplyGeneration || _closed)
                return;
            await Apply(new(), gpuApplyGeneration: applyGeneration);
        });
    }

    private async void FanOverrideSwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_refreshing || _busy || _closed || !_isTuning)
            return;
        bool enable = FanOverrideSwitch.IsChecked == true;
        await Apply(new(ApplyFanOverride: enable));
    }

    private async void FanOption_Checked(object sender, RoutedEventArgs e)
    {
        if (_refreshing || _busy || _closed || !_isTuning || FanOverrideSwitch.IsChecked != true)
            return;
        FanControlMode mode = sender == FanMaxOption ? FanControlMode.Max
            : sender == FanCustomOption ? FanControlMode.Custom
            : FanControlMode.Auto;
        await Apply(new(ApplyFanOverride: true, FanMode: mode));
    }

    private void UpdateProcessorPolicyEnabledState()
    {
        bool isHybrid = _viewModel.IsHybridCpuTopology;
        bool canModifyCpuFrequency = _viewModel.CanModifyCpuFrequency;
        CpuProcessorPolicySwitch.IsEnabled = canModifyCpuFrequency;
        RowPCoreMaxFrequency.IsEnabled = canModifyCpuFrequency;
        RowECoreMaxFrequency.IsEnabled = canModifyCpuFrequency && isHybrid;
    }

    private void LoadProcessorPolicyControls(MainViewModel.QuickTuningState state)
    {
        bool isHybrid = _viewModel.IsHybridCpuTopology;
        UpdateProcessorPolicyTitles(isHybrid);
        RowECoreMaxFrequency.Visibility = VisibilityFor(isHybrid);

        UpdateProcessorPolicyEnabledState();
        CpuProcessorPolicySwitch.IsChecked = state.ApplyCpuProcessorPolicy;
        CpuBoostSwitch.IsChecked = state.ApplyCpuBoost;
        var modeProfile = _viewModel.SavedTuningMode(MainViewModel.ModeByteToIndex(state.PowerMode));
        RefreshBoostControl(modeProfile, state);

        RefreshFrequencyRow(
            RowPCoreMaxFrequency,
            _baseline?.PCoreMaxFrequencyMhz,
            modeProfile,
            modeProfile.CpuPCoreMaxFrequencyMhz,
            state.CpuPCoreMaxFrequencyMhz);
        RefreshFrequencyRow(
            RowECoreMaxFrequency,
            _baseline?.ECoreMaxFrequencyMhz,
            modeProfile,
            modeProfile.CpuECoreMaxFrequencyMhz,
            state.CpuECoreMaxFrequencyMhz);
    }

    private void RefreshBoostControl(Core.Configuration.ModeTuningConfig modeProfile, MainViewModel.QuickTuningState state)
    {
        var resolved = ProcessorPolicyDisplayHelper.ResolveGameBoost(
            _baseline?.BoostMode,
            modeProfile,
            state.ApplyCpuBoost,
            state.CpuBoostMode);
        DropdownCpuBoost.SelectedIndex = resolved.SelectedIndex;
        DropdownCpuBoost.StateText = resolved.StateText;
        DropdownCpuBoost.IsOverridden = resolved.IsOverridden;
        DropdownCpuBoost.CanReset = resolved.CanReset;
        DropdownCpuBoost.ResetToolTip = LocalizationService.Get("Reset_To_Default");
        DropdownCpuBoost.ToolTip = resolved.ToolTip;
    }

    private async void CpuBoostSwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_refreshing || _busy || _closed || !_isTuning)
            return;
        await Apply(new(ApplyCpuBoost: CpuBoostSwitch.IsChecked == true));
    }

    private async void CpuBoostDropdown_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_refreshing || _busy || _closed || !_isTuning || ProfileEnabledSwitch.IsChecked != true ||
            CpuBoostSwitch.IsChecked != true)
            return;
        int boost = DropdownCpuBoost.SelectedIndex;
        if (boost < 0 || boost > 6) return;
        var state = _viewModel.GetQuickTuningState(_generation);
        var modeProfile = state is not null ? _viewModel.SavedTuningMode(MainViewModel.ModeByteToIndex(state.PowerMode)) : null;
        var resolved = ProcessorPolicyDisplayHelper.ResolveGameBoost(
            _baseline?.BoostMode, modeProfile, applyBoost: true, explicitValue: state?.CpuBoostMode);
        if (boost == resolved.InheritedValue)
            await Apply(new(ApplyCpuBoost: true, ClearCpuBoostMode: true));
        else
            await Apply(new(ApplyCpuBoost: true, CpuBoostMode: boost));
    }

    private async void CpuBoost_ResetRequested(object? sender, EventArgs e)
    {
        if (_refreshing || _busy || _closed || !_isTuning || ProfileEnabledSwitch.IsChecked != true ||
            CpuBoostSwitch.IsChecked != true)
            return;
        await Apply(new(ApplyCpuBoost: true, ClearCpuBoostMode: true));
    }

    private void UpdateProcessorPolicyTitles(bool isHybrid)
    {
        RowPCoreMaxFrequency.Title = LocalizationService.Get(isHybrid ? "PCore_Max_Frequency" : "Max_Frequency");
    }

    private void RefreshFrequencyRow(
        SettingSliderRow row,
        ProcessorPolicyControlBaseline? control,
        Core.Configuration.ModeTuningConfig modeProfile,
        int? modeValue,
        int? gameValue)
    {
        var resolved = ProcessorPolicyDisplayHelper.ResolveGameSlider(
            control, modeProfile, modeValue, gameValue, 0,
            ProcessorPolicyDisplayHelper.FormatFrequencyMhz);
        ProcessorPolicyDisplayHelper.ApplyFrequencyDisplay(row, control, resolved);
    }

    private async void CpuProcessorPolicySwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_refreshing || _busy || _closed || !_isTuning)
            return;

        await Apply(new(ApplyCpuProcessorPolicy: CpuProcessorPolicySwitch.IsChecked == true));
    }

    private void HandleFreqDraft(SettingSliderRow row, double newValue)
    {
        if (_refreshing || _closed || !_isTuning || ProfileEnabledSwitch.IsChecked != true ||
            CpuProcessorPolicySwitch.IsChecked != true)
            return;
        int mhz = ProcessorPolicyDisplayHelper.FrequencyFromSlider(row, newValue);
        row.ValueText = ProcessorPolicyDisplayHelper.FormatFrequencyMhz(mhz);
    }

    private async Task HandleFreqCommittedAsync(
        SettingSliderRow row,
        ProcessorPolicyControlBaseline? control,
        double newValue,
        bool isECore)
    {
        if (_refreshing || _busy || _closed || !_isTuning || ProfileEnabledSwitch.IsChecked != true ||
            CpuProcessorPolicySwitch.IsChecked != true)
            return;

        if (_viewModel.GetQuickTuningState(_generation) is not { } state)
            return;

        int mhz = ProcessorPolicyDisplayHelper.FrequencyFromSlider(row, newValue);
        var modeProfile = _viewModel.SavedTuningMode(MainViewModel.ModeByteToIndex(state.PowerMode));
        int? modeVal = isECore ? modeProfile.CpuECoreMaxFrequencyMhz : modeProfile.CpuPCoreMaxFrequencyMhz;
        int? currentVal = isECore ? state.CpuECoreMaxFrequencyMhz : state.CpuPCoreMaxFrequencyMhz;
        var resolved = ProcessorPolicyDisplayHelper.ResolveGameSlider(
            control, modeProfile, modeVal, currentVal, 0,
            ProcessorPolicyDisplayHelper.FormatFrequencyMhz);

        bool clear = !ProcessorPolicyDisplayHelper.FrequencyOverride(mhz, resolved.StaticBaselineForAutoClear).HasValue;
        Change change = isECore
            ? new(ApplyCpuProcessorPolicy: true, CpuECoreMaxFrequencyMhz: clear ? null : mhz, ClearCpuECoreMaxFrequencyMhz: clear)
            : new(ApplyCpuProcessorPolicy: true, CpuPCoreMaxFrequencyMhz: clear ? null : mhz, ClearCpuPCoreMaxFrequencyMhz: clear);
        await Apply(change);
    }

    private void PCoreMaxFreq_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
        HandleFreqDraft(RowPCoreMaxFrequency, e.NewValue);

    private async void PCoreMaxFreq_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
        await HandleFreqCommittedAsync(RowPCoreMaxFrequency, _baseline?.PCoreMaxFrequencyMhz, e.NewValue, isECore: false);

    private void ECoreMaxFreq_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
        HandleFreqDraft(RowECoreMaxFrequency, e.NewValue);

    private async void ECoreMaxFreq_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
        await HandleFreqCommittedAsync(RowECoreMaxFrequency, _baseline?.ECoreMaxFrequencyMhz, e.NewValue, isECore: true);

    private async void SaveProfile(object sender, RoutedEventArgs e) => await Apply(new(), save: true);

    private void ProfileEnabledChanged(object sender, RoutedEventArgs e)
    {
        if (!_isTuning)
            return;
        if (ProfileEnabledSwitch.IsChecked != true)
        {
            _gpuDebouncer.Cancel();
            _pendingGpuWatts = null;
            RefreshTuning();
        }
        UpdateProfileControls();
    }

    private void UpdateProfileControls()
    {
        bool enabled = ProfileEnabledSwitch.IsChecked == true;
        ProfileEnabledSwitch.IsEnabled = !_busy;
        TuningControls.IsEnabled = enabled && !_busy;
        TuningControls.Opacity = enabled ? 1 : 0.65;
        Save.IsEnabled = !_busy && HasProfileChanges(enabled);
    }

    private bool HasProfileChanges(bool enabled) =>
        _savedProfileEnabled != enabled ||
        (enabled && _viewModel.HasQuickTuningChanges(_generation, _pendingGpuWatts));

    private async Task Apply(Change change, bool save = false, int? gpuApplyGeneration = null)
    {
        if (_refreshing || _busy || _closed || !_isTuning)
            return;

        bool profileEnabled = ProfileEnabledSwitch.IsChecked == true;
        bool profileChanged = profileEnabled != _savedProfileEnabled;
        if (save ? !HasProfileChanges(profileEnabled) : !profileEnabled)
            return;

        _busy = true;
        UpdateProfileControls();
        _gpuDebouncer.Cancel();
        try
        {
            string? error = null;
            if (_pendingGpuWatts is int watts)
            {
                _pendingGpuWatts = null;
                error = await _viewModel.ApplyQuickTuningAsync(_generation, new(GpuPowerLimitWatts: watts));
            }
            if (error is null && change != new Change())
                error = await _viewModel.ApplyQuickTuningAsync(_generation, change);
            if (error is null && save)
                error = await _viewModel.SaveQuickTuningAsync(_generation, profileChanged ? profileEnabled : null);
            void CompleteUi()
            {
                if (!_closed)
                {
                    _statusKey = null;
                    Status.SetResourceReference(TextBlock.ForegroundProperty, "WarningTextBrush");
                    Status.Text = error ?? string.Empty;
                    Status.Visibility = VisibilityFor(error is not null);
                    UpdateStatusBarVisibility();
                    if (save && error is null)
                    {
                        _savedProfileEnabled = profileEnabled;
                        ShowStatus("Game_Profile_Saved");
                    }
                    // Skip refresh when a newer GPU draft superseded this apply (avoids stale snap-back).
                    if (gpuApplyGeneration is null || gpuApplyGeneration == _gpuApplyGeneration)
                        RefreshTuning();
                }
                _busy = false;
                UpdateProfileControls();
                // Ensure the latest drafted GPU watts still apply after overlapping async work.
                if (!_closed && _pendingGpuWatts is not null)
                {
                    int trailingGeneration = _gpuApplyGeneration;
                    _gpuDebouncer.Debounce(async () =>
                    {
                        if (trailingGeneration != _gpuApplyGeneration || _closed)
                            return;
                        await Apply(new(), gpuApplyGeneration: trailingGeneration);
                    });
                }
            }
            if (Dispatcher.CheckAccess()) CompleteUi();
            else _ = Dispatcher.BeginInvoke(CompleteUi);
        }
        catch
        {
            if (Dispatcher.CheckAccess())
            {
                _busy = false;
                UpdateProfileControls();
            }
            else
            {
                _ = Dispatcher.BeginInvoke(() =>
                {
                    _busy = false;
                    UpdateProfileControls();
                });
            }
            throw;
        }
    }

    private void ShowStatus(string key, params object[] arguments)
    {
        _statusKey = key;
        _statusArguments = arguments;
        Status.Text = LocalizationService.Format(key, arguments);
        Status.SetResourceReference(TextBlock.ForegroundProperty,
            key == "Game_Profile_Saved" ? "SuccessTextBrush" : "WarningTextBrush");
        Status.Visibility = Visibility.Visible;
        UpdateStatusBarVisibility();
    }

    private void UpdateStatusBarVisibility()
    {
        if (StatusBar is null) return;
        bool visible = Status.Visibility == Visibility.Visible || RetryButton.Visibility == Visibility.Visible;
        StatusBar.Visibility = VisibilityFor(visible);
    }

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);

    [DllImport("user32.dll")]
    private static extern IntPtr GetForegroundWindow();
}
