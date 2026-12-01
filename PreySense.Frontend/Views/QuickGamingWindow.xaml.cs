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
    private readonly UiDebouncer _gpuDebouncer = new(TimeSpan.FromMilliseconds(180));
    private readonly long _generation;
    private readonly bool _isTuning;
    private bool _refreshing;
    private bool _busy;
    private bool _closed;
    private bool _isDismissing;
    private bool _allowImmediateClose;
    private int? _pendingGpuWatts;
    private string? _statusKey;
    private object[] _statusArguments = [];
    private GameCardItem? _lastFailedCard;
    private GameCardItem[] _allCards = [];
    private readonly Dictionary<string, (DateTime LastWriteUtc, long Length, ImageSource? Bitmap)> _artworkCache = new(StringComparer.OrdinalIgnoreCase);
    private const int MaxCachedBitmaps = 90;

    internal bool ShouldRestoreFocus { get; set; }
    internal bool SuppressFocusRestore { get; set; }
    internal event Action? DismissStarted;

    internal QuickGamingWindow(MainViewModel viewModel, Action? openGames = null)
    {
        _viewModel = viewModel;
        _ = openGames;
        InitializeComponent();
        _isTuning = viewModel.TryGetQuickTuningSession(out _generation, out var profile) && profile is not null;

        if (_isTuning)
        {
            Width = MinWidth = 500;
            Height = double.NaN;
            SizeToContent = SizeToContent.Height;
            Launcher.Visibility = Visibility.Collapsed;
            Tuning.Visibility = Visibility.Visible;
            ActiveTitle.Text = new GameCardItem(profile!).DisplayName;
            Pl1Row.ValueCommitted += CpuLimitsChanged;
            Pl2Row.ValueCommitted += CpuLimitsChanged;
            _viewModel.QuickTuningSessionChanged += SessionChanged;
            _viewModel.PropertyChanged += OnTuningVmPropertyChanged;
            RefreshTuning();
            Loaded += async (_, _) =>
            {
                ModeRow.MoveFocus(new TraversalRequest(FocusNavigationDirection.First));
                if (_viewModel.GpuPowerCapState is null)
                {
                    await _viewModel.RefreshGpuPowerCapAsync();
                    if (!_closed)
                        RefreshTuning();
                }
                string? artworkPath = GetPreferredPortraitPath(profile!);
                if (!string.IsNullOrWhiteSpace(artworkPath) &&
                    !artworkPath.EndsWith(".ico", StringComparison.OrdinalIgnoreCase))
                {
                    int decodeWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(ActiveArtwork, 72, minWidth: 160);
                    _ = Task.Run(() => ArtworkDecodeHelper.LoadFrozenBitmap(artworkPath, decodeWidth))
                        .ContinueWith(t =>
                        {
                            if (!_closed && t.IsCompletedSuccessfully && t.Result is { } bitmap)
                                ActiveArtwork.Source = bitmap;
                        }, CancellationToken.None, TaskContinuationOptions.None, TaskScheduler.FromCurrentSynchronizationContext());
                }
            };
        }
        else
        {
            _viewModel.GameProfiles.CollectionChanged += GameProfiles_CollectionChanged;
            _viewModel.GameFavoriteChanged += OnGameFavoriteChanged;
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
            ActiveArtwork.Source = null;
        }
        else
        {
            _viewModel.GameProfiles.CollectionChanged -= GameProfiles_CollectionChanged;
            _viewModel.GameFavoriteChanged -= OnGameFavoriteChanged;
        }
        GameRows.ItemsSource = null;
        _artworkCache.Clear();
        _allCards = [];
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
            RefreshTuning();
        }
        if (_statusKey is not null)
            Status.Text = LocalizationService.Format(_statusKey, _statusArguments);
    }

    private void SearchChanged(object sender, TextChangedEventArgs e)
    {
        if (RetryButton is not null)
            RetryButton.Visibility = Visibility.Collapsed;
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
        _allCards = _viewModel.GameProfiles.Select(profile => new GameCardItem(profile)).ToArray();
        RefreshLibrary();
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

    private void LauncherTitle_ToolTipOpening(object sender, ToolTipEventArgs e)
    {
        if (sender is not TextBlock title)
        {
            e.Handled = true;
            return;
        }

        title.Measure(new Size(double.PositiveInfinity, title.ActualHeight));
        if (title.DesiredSize.Width <= title.ActualWidth + 0.5)
            e.Handled = true;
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
        var cards = GameCardItem.OrderFavoritesFirst(filtered).Chunk(3).ToArray();
        GameRows.ItemsSource = cards;
        EmptyLibraryPanel.Visibility = hasGames ? Visibility.Collapsed : Visibility.Visible;
        EmptyText.Visibility = hasGames && cards.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    private void LoadCardArtwork(object sender, RoutedEventArgs e) => SetCardArtwork((Image)sender);

    private void CardArtworkChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        var image = (Image)sender;
        if (image.IsLoaded)
            SetCardArtwork(image);
    }

    private void SetCardArtwork(Image image)
    {
        if (image.DataContext is not GameCardItem card)
        {
            image.Source = null;
            return;
        }

        string? path = GetPreferredPortraitPath(card.Profile);
        if (string.IsNullOrWhiteSpace(path))
        {
            image.Source = null;
            ResolvePortraitArtworkForCard(card, image);
            return;
        }

        if (path.EndsWith(".ico", StringComparison.OrdinalIgnoreCase))
        {
            image.Source = null;
            int iconDecodeWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(image, 44, minWidth: 96);
            _ = Task.Run(() => ArtworkDecodeHelper.LoadFrozenBitmap(path, iconDecodeWidth))
                .ContinueWith(t =>
                {
                    if (_closed || !ReferenceEquals(image.DataContext, card))
                        return;
                    if (t.IsCompletedSuccessfully && t.Result is { } iconBitmap)
                        card.SetAppIcon(iconBitmap);
                }, CancellationToken.None, TaskContinuationOptions.None, TaskScheduler.FromCurrentSynchronizationContext());
            return;
        }

        if (TryGetFileStamp(path, out var lastWriteUtc, out long length) &&
            _artworkCache.TryGetValue(path, out var cached) &&
            cached.LastWriteUtc == lastWriteUtc &&
            cached.Length == length)
        {
            image.Source = cached.Bitmap;
            if (cached.Bitmap is not null)
                card.SetArtwork(cached.Bitmap);
            return;
        }

        image.Source = null;
        int decodeWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(image, 206, minWidth: 300);
        _ = Task.Run(() =>
            {
                TryGetFileStamp(path, out var stampUtc, out long stampLength);
                var bitmap = ArtworkDecodeHelper.LoadFrozenBitmap(path, decodeWidth);
                return (stampUtc, stampLength, bitmap);
            })
            .ContinueWith(t =>
            {
                if (_closed)
                    return;
                var (stampUtc, stampLength, bitmap) = t.IsCompletedSuccessfully ? t.Result : (DateTime.MinValue, 0L, null);
                if (_artworkCache.Count >= MaxCachedBitmaps)
                    _artworkCache.Clear();
                _artworkCache[path] = (stampUtc, stampLength, bitmap);
                if (ReferenceEquals(image.DataContext, card) && image.IsLoaded)
                {
                    image.Source = bitmap;
                    if (bitmap is not null)
                        card.SetArtwork(bitmap);
                }
            }, CancellationToken.None, TaskContinuationOptions.None, TaskScheduler.FromCurrentSynchronizationContext());
    }

    private static string? GetPreferredPortraitPath(GameProfile profile)
    {
        if (!string.IsNullOrWhiteSpace(profile.CustomArtworkPath) && File.Exists(profile.CustomArtworkPath))
            return profile.CustomArtworkPath;
        if (!string.IsNullOrWhiteSpace(profile.CachedArtworkPath) && File.Exists(profile.CachedArtworkPath))
        {
            if (profile.CachedArtworkPath.EndsWith(".ico", StringComparison.OrdinalIgnoreCase) ||
                GameArtworkService.IsPortraitImageFile(profile.CachedArtworkPath))
                return profile.CachedArtworkPath;
        }
        return null;
    }

    private void ResolvePortraitArtworkForCard(GameCardItem card, Image image)
    {
        if (_closed)
            return;

        int decodeWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(image, 206, minWidth: 300);
        int iconDecodeWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(image, 44, minWidth: 96);
        var profileSnapshot = card.Profile.Copy();
        var gamesConfig = Core.Configuration.ConfigurationService.Instance.GetCurrent().Games;
        _ = Task.Run(async () =>
            {
                using var artwork = new GameArtworkService(imageDecodeValidator: ArtworkDecodeHelper.CanDecode);
                string? resolvedPath = await artwork.ResolveArtworkAsync(profileSnapshot, gamesConfig).ConfigureAwait(false);
                if (string.IsNullOrWhiteSpace(resolvedPath))
                    return (Path: (string?)null, IsIcon: false, Stamp: DateTime.MinValue, Length: 0L, Bitmap: (System.Windows.Media.Imaging.BitmapSource?)null);
                bool isIcon = resolvedPath.EndsWith(".ico", StringComparison.OrdinalIgnoreCase);
                if (!isIcon && !GameArtworkService.IsPortraitImageFile(resolvedPath) && string.IsNullOrWhiteSpace(profileSnapshot.CustomArtworkPath))
                    return (Path: (string?)null, IsIcon: false, Stamp: DateTime.MinValue, Length: 0L, Bitmap: (System.Windows.Media.Imaging.BitmapSource?)null);
                TryGetFileStamp(resolvedPath, out var stampUtc, out long stampLength);
                var bitmap = ArtworkDecodeHelper.LoadFrozenBitmap(resolvedPath, isIcon ? iconDecodeWidth : decodeWidth);
                return (Path: (string?)resolvedPath, IsIcon: isIcon, Stamp: stampUtc, Length: stampLength, Bitmap: bitmap);
            })
            .ContinueWith(t =>
            {
                if (_closed || !t.IsCompletedSuccessfully || t.Result.Path is not { } resolvedPath)
                    return;
                card.Profile.CachedArtworkPath = resolvedPath;
                if (t.Result.IsIcon)
                {
                    if (ReferenceEquals(image.DataContext, card) && t.Result.Bitmap is { } iconBitmap)
                        card.SetAppIcon(iconBitmap);
                    return;
                }
                if (_artworkCache.Count >= MaxCachedBitmaps)
                    _artworkCache.Clear();
                _artworkCache[resolvedPath] = (t.Result.Stamp, t.Result.Length, t.Result.Bitmap);
                if (ReferenceEquals(image.DataContext, card) && image.IsLoaded)
                {
                    image.Source = t.Result.Bitmap;
                    if (t.Result.Bitmap is not null)
                        card.SetArtwork(t.Result.Bitmap);
                }
            }, CancellationToken.None, TaskContinuationOptions.None, TaskScheduler.FromCurrentSynchronizationContext());
    }

    private static bool TryGetFileStamp(string path, out DateTime lastWriteUtc, out long length)
    {
        try
        {
            var info = new FileInfo(path);
            if (info.Exists)
            {
                lastWriteUtc = info.LastWriteTimeUtc;
                length = info.Length;
                return true;
            }
        }
        catch { }
        lastWriteUtc = DateTime.MinValue;
        length = 0;
        return false;
    }

    private void ReleaseCardArtwork(object sender, RoutedEventArgs e) => ((Image)sender).Source = null;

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
        _ = _viewModel.AddGameProfilePath(picker.FileName);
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
        if (dialog.ShowDialog() == true && dialog.SelectedProfiles.Count > 0)
            _ = _viewModel.AddDiscoveredGameProfiles(dialog.SelectedProfiles);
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

        using var _ = AutoHideScope.Enter();
        var configWindow = new GameConfigWindow(_viewModel, card.Profile)
        {
            Owner = this
        };
        configWindow.Show();
    }

    private void RetryLaunch(object sender, RoutedEventArgs e)
    {
        if (_lastFailedCard is { } card)
            TryLaunchCard(card);
    }

    private async void TryLaunchCard(GameCardItem card)
    {
        using var scope = AutoHideScope.Enter();
        var result = _launcher.Launch(card.Profile);
        if (result.Success)
        {
            _lastFailedCard = null;
            RetryButton.Visibility = Visibility.Collapsed;
            await _viewModel.NotifyGameLaunchedAsync(card.Profile, result.ProcessId);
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
            or nameof(MainViewModel.GpuPowerLimitUnavailableTooltip))
        {
            if (Dispatcher.CheckAccess())
                RefreshTuning();
            else
                _ = Dispatcher.BeginInvoke(RefreshTuning);
        }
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

            CpuBoostSection.Visibility = VisibilityFor(_viewModel.CanQuickTuneCpuBoost);
            CpuBoostSwitch.IsChecked = state.ApplyCpuBoost;
            BoostRow.ItemsSource = _viewModel.GameCpuBoostNames;
            BoostRow.SelectedIndex = state.CpuBoostMode;

            bool canCpuLimits = _viewModel.CanQuickTuneCpuLimits &&
                state.CpuPl1Watts >= Pl1Row.Minimum && state.CpuPl2Watts >= Pl2Row.Minimum;
            CpuLimitsSection.Visibility = VisibilityFor(canCpuLimits);
            CpuLimitsSwitch.IsChecked = state.ApplyCpuLimits;
            Pl1Row.Value = state.CpuPl1Watts;
            Pl2Row.Value = state.CpuPl2Watts;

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
                int watts = MainViewModel.SnapToFiveWatts(rawWatts, limits.Minimum, limits.Maximum);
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
            FanCustomOption.IsChecked = state.FanMode == FanControlMode.Custom;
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

    private async void CpuBoostSwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_refreshing || _busy || _closed || !_isTuning)
            return;
        await Apply(new(ApplyCpuBoost: CpuBoostSwitch.IsChecked == true));
    }

    private async void BoostChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_refreshing || _busy || _closed || !_isTuning)
            return;
        if (BoostRow.SelectedIndex >= 0)
            await Apply(new(ApplyCpuBoost: true, CpuBoostMode: BoostRow.SelectedIndex));
    }

    private async void CpuLimitsSwitch_Changed(object sender, RoutedEventArgs e)
    {
        if (_refreshing || _busy || _closed || !_isTuning)
            return;
        await Apply(new(ApplyCpuLimits: CpuLimitsSwitch.IsChecked == true));
    }

    private async void CpuLimitsChanged(object? sender, EventArgs e)
    {
        if (_refreshing || _busy || _closed || !_isTuning)
            return;
        int pl1 = (int)Pl1Row.Value;
        int pl2 = (int)Pl2Row.Value;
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

    private void GpuChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_refreshing || _busy || _closed || !_isTuning)
            return;
        int watts = MainViewModel.SnapToFiveWatts(e.NewValue, (int)GpuRow.Minimum, (int)GpuRow.Maximum);
        GpuRow.ValueText = $"{watts} W";
        _pendingGpuWatts = watts;
        _gpuDebouncer.Debounce(async () => await Apply(new()));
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

    private async void SaveProfile(object sender, RoutedEventArgs e) => await Apply(new(), save: true);

    private async Task Apply(Change change, bool save = false)
    {
        if (_refreshing || _busy || _closed || !_isTuning)
            return;

        _busy = true;
        TuningControls.IsEnabled = Save.IsEnabled = false;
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
                error = await _viewModel.SaveQuickTuningAsync(_generation);
            void CompleteUi()
            {
                if (!_closed)
                {
                    _statusKey = null;
                    Status.Text = error ?? string.Empty;
                    Status.Visibility = VisibilityFor(error is not null);
                    if (save && error is null)
                        ShowStatus("Game_Profile_Saved");
                    RefreshTuning();
                }
                _busy = false;
                TuningControls.IsEnabled = Save.IsEnabled = true;
            }
            if (Dispatcher.CheckAccess()) CompleteUi();
            else _ = Dispatcher.BeginInvoke(CompleteUi);
        }
        catch
        {
            if (Dispatcher.CheckAccess())
            {
                _busy = false;
                TuningControls.IsEnabled = Save.IsEnabled = true;
            }
            else
            {
                _ = Dispatcher.BeginInvoke(() =>
                {
                    _busy = false;
                    TuningControls.IsEnabled = Save.IsEnabled = true;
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
        Status.Visibility = Visibility.Visible;
    }

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);

    [DllImport("user32.dll")]
    private static extern IntPtr GetForegroundWindow();
}
