using System.Collections.ObjectModel;
using System.Collections.Specialized;
using System.ComponentModel;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using PreySense.Core.Configuration;
using PreySense.Core.Games;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Frontend.Views;

public partial class GamesWindow : Window
{
    private readonly GameArtworkService _artworkService = new(imageDecodeValidator: ArtworkDecodeHelper.CanDecode);
    private readonly GameLauncher _gameLauncher = new();
    private readonly UiDebouncer _steamGridDbKeyDebouncer = new(TimeSpan.FromMilliseconds(350));
    private readonly ObservableCollection<GameCardRow> _cardRows = new();
    private readonly List<GameCardItem> _allCardItems = new();
    private MainViewModel? _viewModel;
    private readonly GameCardArtworkLoader _artworkLoader;
    private const int FixedColumns = 5;
    private bool _isClosed;
    private bool _isLoadingSteamGridDbKey;
    private bool _steamGridDbKeyDirty;
    private bool _librarySizingQueued;
    private bool _libraryPrimed;
    private GameConfigWindow? _configurationWindow;

    public GamesWindow()
    {
        _artworkLoader = new GameCardArtworkLoader(_artworkService);
        InitializeComponent();
        LibrarySettingsPopup.CustomPopupPlacementCallback = PlaceLibrarySettingsPopup;
        GameRowsControl.ItemsSource = _cardRows;
        ApplyContentBasedHeight();

        Loaded += (_, _) =>
        {
            ApplyContentBasedHeight();
            RebuildLibraryItems();
            _libraryPrimed = true;
            if (IsVisible)
            {
                QueueLibrarySizing();
            }
        };
        LocationChanged += (_, _) => { LibrarySettingsPopup.IsOpen = false; QueueLibrarySizing(); };
        DpiChanged += (_, e) =>
        {
            // DpiChanged is a bubbling routed event; ignore child visual/popup DPI notifications.
            if (!ReferenceEquals(e.OriginalSource, this))
                return;
            LibrarySettingsPopup.IsOpen = false;
            QueueLibrarySizing();
        };
        Deactivated += (_, _) =>
        {
            // Focusing a control inside the Popup activates its HWND and deactivates this window;
            // only dismiss when focus did not move into the popup itself.
            if (!LibrarySettingsHost.IsKeyboardFocusWithin)
                LibrarySettingsPopup.IsOpen = false;
        };
        LibrarySettingsHost.IsKeyboardFocusWithinChanged += (_, e) =>
        {
            if (LibrarySettingsPopup.IsOpen && e.NewValue is false && !IsActive)
                LibrarySettingsPopup.IsOpen = false;
        };
        PreviewMouseDown += (_, _) =>
        {
            // Keep the gear itself clickable when open; close on other window clicks.
            if (LibrarySettingsPopup.IsOpen && !BtnLibrarySettings.IsMouseOver && !LibrarySettingsHost.IsMouseOver)
                LibrarySettingsPopup.IsOpen = false;
        };
        LibraryToolbar.SizeChanged += (_, _) => QueueLibrarySizing();
        LibraryStatus.SizeChanged += (_, _) => QueueLibrarySizing();

        IsVisibleChanged += (_, _) =>
        {
            if (IsVisible)
            {
                if (!_libraryPrimed)
                    return;
                QueueLibrarySizing();
            }
            else
            {
                LibrarySettingsPopup.IsOpen = false;
                FlushSteamGridDbApiKey();
                _artworkLoader.Pause();
            }
        };

        DataContextChanged += (_, _) => AttachViewModel(DataContext as MainViewModel);

        Closing += (_, _) => LibrarySettingsPopup.IsOpen = false;
        Closed += (_, _) =>
        {
            FlushSteamGridDbApiKey();
            _isClosed = true;
            _steamGridDbKeyDebouncer.Dispose();
            DetachViewModel();
            _artworkLoader.Dispose();
            _artworkService.Dispose();
            DataContext = null;
        };
    }

    private void QueueLibrarySizing()
    {
        if (!IsLoaded || !IsVisible || _isClosed || _librarySizingQueued)
            return;
        _librarySizingQueued = true;
        Dispatcher.BeginInvoke(DispatcherPriority.Render, new Action(() =>
        {
            _librarySizingQueued = false;
            if (!_isClosed && IsVisible)
                ApplyContentBasedHeight();
        }));
    }

    private void ApplyContentBasedHeight()
    {
        Size work = WindowSystemShadow.GetMonitorWorkAreaSize(this);
        MaxHeight = Math.Max(1, work.Height - 16);
        MaxWidth = Math.Max(1, work.Width - 16);

        double chrome = LibraryToolbarRow.ActualHeight > 0
            ? LibraryTitleRow.ActualHeight + LibraryToolbarRow.ActualHeight + LibraryStatusRow.ActualHeight
                + LibraryViewport.Margin.Top + LibraryViewport.Margin.Bottom
                + LibraryShell.BorderThickness.Top + LibraryShell.BorderThickness.Bottom
            : 152;
        double scale = VisualTreeHelper.GetDpi(this).DpiScaleY;
        double rowHeight = GamesLibraryViewport.RowHeightForDpi(scale);
        int rows = GamesLibraryViewport.FitVisibleRows(MaxHeight - chrome, rowHeight);
        LibraryViewport.RowHeight = rowHeight;
        LibraryViewport.Height = rows * rowHeight;
        UpdateScrollbarVisibility();
        Height = Math.Min(MaxHeight, chrome + LibraryViewport.Height);
    }

    private void AttachViewModel(MainViewModel? vm)
    {
        DetachViewModel();
        _viewModel = vm;
        if (_viewModel is null) return;

        _viewModel.PropertyChanged += ViewModel_PropertyChanged;
        _viewModel.GameProfiles.CollectionChanged += GameProfiles_CollectionChanged;
        _viewModel.GameFavoriteChanged += OnGameFavoriteChanged;
        _viewModel.GameLastPlayedChanged += OnGameLastPlayedChanged;
        // First library materialization waits for Loaded so cold open does not rebuild twice.
        if (_libraryPrimed)
            RebuildLibraryItems();
    }

    private void DetachViewModel()
    {
        if (_viewModel is null) return;
        _viewModel.PropertyChanged -= ViewModel_PropertyChanged;
        _viewModel.GameProfiles.CollectionChanged -= GameProfiles_CollectionChanged;
        _viewModel.GameFavoriteChanged -= OnGameFavoriteChanged;
        _viewModel.GameLastPlayedChanged -= OnGameLastPlayedChanged;
        _viewModel = null;
    }

    private void ViewModel_PropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(MainViewModel.GameModeStatus))
            UpdateStatusBanner(_viewModel?.GameModeStatus);
    }

    private void GameProfiles_CollectionChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        if (!Dispatcher.CheckAccess())
        {
            _ = Dispatcher.BeginInvoke(() => GameProfiles_CollectionChanged(sender, e));
            return;
        }
        RebuildLibraryItems();
    }

    private void OnGameLastPlayedChanged()
    {
        if (SortDropdown.SelectedIndex == (int)GameLibrarySort.LastPlayed)
            RebuildRowsOnly();
    }

    private void OnGameFavoriteChanged(GameProfile profile)
    {
        _allCardItems.FirstOrDefault(card => card.Profile.Id == profile.Id)?.RefreshFavorite();
        if (SortDropdown.SelectedIndex is (int)GameLibrarySort.Favorites)
            RebuildRowsOnly();
    }

    private void ToggleFavorite_Click(object sender, RoutedEventArgs e)
    {
        e.Handled = true;
        if (sender is FrameworkElement { DataContext: GameCardItem card } &&
            _viewModel?.TryToggleGameFavorite(card.Profile) == false)
            UpdateStatusBanner(LocalizationService.Get("Could_not_save_game_favorite"));
    }

    private void RebuildLibraryItems()
    {
        _allCardItems.Clear();
        if (_viewModel is not null)
        {
            foreach (var profile in _viewModel.GameProfiles)
            {
                if (profile is not null)
                    _allCardItems.Add(new GameCardItem(profile));
            }
        }

        RebuildRowsOnly();
    }

    private void RebuildRowsOnly()
    {
        string query = SearchBox?.Text?.Trim() ?? string.Empty;
        int sortIndex = SortDropdown?.SelectedIndex ?? 0;

        IEnumerable<GameCardItem> filtered = _allCardItems;
        if (!string.IsNullOrEmpty(query))
        {
            filtered = filtered.Where(item =>
                item.DisplayName.Contains(query, StringComparison.OrdinalIgnoreCase) ||
                item.ModeTitle.Contains(query, StringComparison.OrdinalIgnoreCase) ||
                item.SubtitleText.Contains(query, StringComparison.OrdinalIgnoreCase));
        }

        var sort = Enum.IsDefined((GameLibrarySort)sortIndex)
            ? (GameLibrarySort)sortIndex
            : GameLibrarySort.NameAscending;
        var list = GameCardItem.OrderBy(filtered, sort).ToList();
        // Resetting the rows unloads realized covers and cancels their artwork requests.
        if (!_cardRows.SelectMany(row => row.Items).SequenceEqual(list))
        {
            _cardRows.Clear();
            for (int i = 0; i < list.Count; i += FixedColumns)
            {
                int count = Math.Min(FixedColumns, list.Count - i);
                _cardRows.Add(new GameCardRow(list.GetRange(i, count), FixedColumns));
            }
            UpdateScrollbarVisibility();
        }

        int totalCount = _allCardItems.Count;

        if (list.Count == 0)
        {
            EmptyLibraryPanel.Visibility = Visibility.Visible;
            EmptyLibraryTitle.Text = LocalizationService.Get(totalCount == 0 ? "No_games_in_your_library" : "No_matching_games");
            EmptyLibrarySubtitle.Text = LocalizationService.Get(totalCount == 0
                ? "Games_Empty_Library_Description"
                : "Try_a_different_search_term_or_clear_your_search_filter");
        }
        else
        {
            EmptyLibraryPanel.Visibility = Visibility.Collapsed;
        }
    }

    private void UpdateScrollbarVisibility()
    {
        int capacity = GamesLibraryViewport.FitVisibleRows(LibraryViewport.Height, LibraryViewport.RowHeight);
        ScrollViewer.SetVerticalScrollBarVisibility(GameRowsControl,
            _cardRows.Count > capacity ? ScrollBarVisibility.Auto : ScrollBarVisibility.Disabled);
    }

    private void ArtworkLoaded(object sender, RoutedEventArgs e) => _artworkLoader.Track(sender, e);
    private void ArtworkUnloaded(object sender, RoutedEventArgs e) => _artworkLoader.Untrack(sender, e);
    private void ArtworkDataChanged(object sender, DependencyPropertyChangedEventArgs e) => _artworkLoader.Recycle(sender, e);
    private void ArtworkVisibilityChanged(object sender, DependencyPropertyChangedEventArgs e) => _artworkLoader.VisibilityChanged(sender, e);

    private void UpdateStatusBanner(string? message)
    {
        if (string.IsNullOrWhiteSpace(message))
        {
            WindowStatusText.Text = string.Empty;
            WindowStatusText.Visibility = Visibility.Collapsed;
        }
        else
        {
            WindowStatusText.Text = message;
            WindowStatusText.Visibility = Visibility.Visible;
        }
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

    private static CustomPopupPlacement[] PlaceLibrarySettingsPopup(Size popupSize, Size targetSize, Point offset) =>
    [
        new(new Point(targetSize.Width - popupSize.Width + offset.X, targetSize.Height + 4 + offset.Y),
            PopupPrimaryAxis.Horizontal),
        new(new Point(targetSize.Width - popupSize.Width + offset.X, -popupSize.Height - 4 + offset.Y),
            PopupPrimaryAxis.Horizontal)
    ];

    private void LibrarySettings_Click(object sender, RoutedEventArgs e)
    {
        LibrarySettingsPopup.IsOpen = !LibrarySettingsPopup.IsOpen;
    }

    private void LibrarySettingsPopup_Opened(object? sender, EventArgs e)
    {
        LoadSteamGridDbApiKey();
        if (Motion.IsAllowed(LibrarySettingsHost))
        {
            LibrarySettingsHost.BeginAnimation(OpacityProperty,
                new DoubleAnimation(0.78, 1, Motion.Popup) { EasingFunction = Motion.EaseOut, FillBehavior = FillBehavior.Stop });
            LibrarySettingsShift.BeginAnimation(TranslateTransform.YProperty,
                new DoubleAnimation(-4, 0, Motion.Popup) { EasingFunction = Motion.EaseOut, FillBehavior = FillBehavior.Stop });
        }
        SteamGridDbApiKeyBox.Focus();
    }

    private void LibrarySettingsPopup_Closed(object? sender, EventArgs e)
    {
        FlushSteamGridDbApiKey();
        LibrarySettingsHost.BeginAnimation(OpacityProperty, null);
        LibrarySettingsShift.BeginAnimation(TranslateTransform.YProperty, null);
    }

    private void LibrarySettingsPopup_PreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key != Key.Escape || !LibrarySettingsPopup.IsOpen) return;
        LibrarySettingsPopup.IsOpen = false;
        BtnLibrarySettings.Focus();
        e.Handled = true;
    }

    private void LoadSteamGridDbApiKey()
    {
        _steamGridDbKeyDebouncer.Cancel();
        _steamGridDbKeyDirty = false;
        _isLoadingSteamGridDbKey = true;
        try
        {
            SteamGridDbApiKeyBox.Password = ConfigurationService.Instance.GetArtworkSettings().SteamGridDbApiKey ?? string.Empty;
        }
        finally
        {
            _isLoadingSteamGridDbKey = false;
        }
    }

    private void SteamGridDbApiKeyBox_PasswordChanged(object sender, RoutedEventArgs e)
    {
        if (_isLoadingSteamGridDbKey || _isClosed)
            return;

        _steamGridDbKeyDirty = true;
        _steamGridDbKeyDebouncer.Debounce(CommitSteamGridDbApiKey);
    }

    private void SteamGridDbApiKeyBox_LostKeyboardFocus(object sender, KeyboardFocusChangedEventArgs e)
        => FlushSteamGridDbApiKey();

    private void SteamGridDbApiKeyBox_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter)
        {
            FlushSteamGridDbApiKey();
            e.Handled = true;
        }
    }

    private void FlushSteamGridDbApiKey()
    {
        _steamGridDbKeyDebouncer.Cancel();
        CommitSteamGridDbApiKey();
    }

    private void CommitSteamGridDbApiKey()
    {
        if (_isClosed || !_steamGridDbKeyDirty)
            return;

        string trimmed = SteamGridDbApiKeyBox.Password?.Trim() ?? string.Empty;
        if (!string.Equals(SteamGridDbApiKeyBox.Password, trimmed, StringComparison.Ordinal) &&
            !SteamGridDbApiKeyBox.IsKeyboardFocused)
        {
            _isLoadingSteamGridDbKey = true;
            try
            {
                SteamGridDbApiKeyBox.Password = trimmed;
            }
            finally
            {
                _isLoadingSteamGridDbKey = false;
            }
        }

        string? nextKey = string.IsNullOrWhiteSpace(trimmed) ? null : trimmed;
        string? currentKey = ConfigurationService.Instance.GetArtworkSettings().SteamGridDbApiKey;
        string? normalizedCurrent = string.IsNullOrWhiteSpace(currentKey) ? null : currentKey.Trim();

        if (string.Equals(nextKey, normalizedCurrent, StringComparison.Ordinal))
        {
            _steamGridDbKeyDirty = false;
            return;
        }

        ConfigurationService.Instance.SetSteamGridDbApiKey(nextKey);
        _steamGridDbKeyDirty = false;
        if (nextKey is not null)
        {
            foreach (var item in _allCardItems)
            {
                if (!item.HasArtwork)
                    item.ClearArtwork();
            }
        }
    }

    private void AddGame_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel is null) return;
        using (Services.AutoHideScope.Enter())
        {
            var picker = new Microsoft.Win32.OpenFileDialog
            {
                Title = LocalizationService.Get("Select_a_game_executable"),
                Filter = LocalizationService.Get("Executable_filter"),
                CheckFileExists = true
            };
            if (picker.ShowDialog(this) != true) return;
            var added = _viewModel.AddGameProfilePath(picker.FileName);
            if (added is not null)
                UpdateStatusBanner(LocalizationService.Format("Added_0", added.DisplayName));
            else
                UpdateStatusBanner(LocalizationService.Get("Settings_Save_Failed"));
        }
    }

    private void ScanFolder_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel is null) return;
        var dialog = new GameDiscoveryDialog(GameDiscoveryMode.FolderScan, _viewModel) { Owner = this };
        if (dialog.ShowDialog() == true && dialog.SelectedProfiles.Count > 0)
        {
            ShowImportResult(_viewModel.AddDiscoveredGameProfiles(dialog.SelectedProfiles));
        }
    }

    private void ImportSteam_Click(object sender, RoutedEventArgs e) => ImportStore(GameStorePlatform.Steam);

    private void ImportEpic_Click(object sender, RoutedEventArgs e) => ImportStore(GameStorePlatform.Epic);

    private void ImportGog_Click(object sender, RoutedEventArgs e) => ImportStore(GameStorePlatform.Gog);

    private void ImportXbox_Click(object sender, RoutedEventArgs e) => ImportStore(GameStorePlatform.Xbox);

    private void ImportStores_Click(object sender, RoutedEventArgs e) => ImportStore(null);

    private void ImportStore(GameStorePlatform? store)
    {
        if (_viewModel is null) return;
        var dialog = new GameDiscoveryDialog(GameDiscoveryMode.StoreImport, _viewModel, store) { Owner = this };
        if (dialog.ShowDialog() == true && dialog.SelectedProfiles.Count > 0)
        {
            ShowImportResult(_viewModel.AddDiscoveredGameProfiles(dialog.SelectedProfiles));
        }
    }

    private void ShowImportResult(int? added) => UpdateStatusBanner(added is int count
        ? LocalizationService.Format(count == 1 ? "Imported_Game_One" : "Imported_Games_Many", count)
        : LocalizationService.Get("Settings_Save_Failed"));

    private async void ClearCache_Click(object sender, RoutedEventArgs e)
    {
        _artworkLoader.Pause();
        await Task.Run(_artworkService.ClearCache);
        GameArtworkBitmapCache.InvalidateDirectory(_artworkService.CacheDirectory);
        if (_isClosed)
            return;
        _viewModel?.ClearCachedArtworkPaths();
        _artworkLoader.ReloadVisible();
        UpdateStatusBanner(LocalizationService.Get("Artwork_cache_cleared"));
    }

    protected override void OnPreviewKeyDown(KeyEventArgs e)
    {
        base.OnPreviewKeyDown(e);
        if (!e.Handled && e.Key == Key.Escape && LibrarySettingsPopup.IsOpen)
        {
            LibrarySettingsPopup.IsOpen = false;
            BtnLibrarySettings.Focus();
            e.Handled = true;
            return;
        }
        if (!e.Handled && e.Key == Key.F && Keyboard.Modifiers == ModifierKeys.Control)
        {
            SearchBox.Focus();
            SearchBox.SelectAll();
            e.Handled = true;
        }
    }

    private void SearchBox_TextChanged(object sender, TextChangedEventArgs e)
    {
        RebuildRowsOnly();
    }

    private void SortDropdown_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (IsLoaded)
            RebuildRowsOnly();
    }

    private void ConfigureCard_Click(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { DataContext: GameCardItem item })
        {
            e.Handled = true;
            OpenConfigForCard(item);
        }
    }

    private void OpenConfigForCard(GameCardItem item)
    {
        if (_viewModel is null) return;
        if (_configurationWindow is { } current)
        {
            if (current.IsVisible) current.Activate();
            return;
        }

        using var autoHideScope = AutoHideScope.Enter();
        GameConfigWindow? configWindow = null;
        try
        {
            configWindow = new GameConfigWindow(_viewModel, item.Profile) { Owner = this };
            _configurationWindow = configWindow;
            configWindow.ArtworkRefreshed += item.SetArtwork;
            configWindow.Closed += ConfigurationClosed;
            _viewModel.SelectedGameProfile = item.Profile;
            configWindow.Show();
            if (!configWindow.IsVisible)
                throw new InvalidOperationException("Game Configuration remained hidden after Show.");
            configWindow.Activate();
        }
        catch (Exception ex)
        {
            if (configWindow is not null)
            {
                configWindow.Closed -= ConfigurationClosed;
                configWindow.ArtworkRefreshed -= item.SetArtwork;
                configWindow.Close();
            }
            _configurationWindow = null;
            AppLogger.Error($"Opening game configuration for profile {item.Profile.Id} failed: {ex}");
            UpdateStatusBanner(LocalizationService.Get("Game_Configuration_Open_Failed"));
        }

        void ConfigurationClosed(object? sender, EventArgs args)
        {
            var closed = (GameConfigWindow)sender!;
            closed.Closed -= ConfigurationClosed;
            closed.ArtworkRefreshed -= item.SetArtwork;
            _configurationWindow = null;
            if (!_isClosed && (closed.WasRemoved || closed.WasModified))
            {
                RebuildLibraryItems();
                if (closed.WasRemoved)
                {
                    Dispatcher.BeginInvoke(DispatcherPriority.Input, () =>
                    {
                        if (!_isClosed && IsVisible)
                            Activate();
                    });
                }
            }
        }
    }

    private void LaunchCard_Click(object sender, RoutedEventArgs e)
    {
        e.Handled = true;
        if (sender is FrameworkElement { DataContext: GameCardItem item })
            LaunchProfile(item.Profile, runAsAdminOverride: null);
    }

    private bool _isLaunching;

    private void LaunchProfile(GameProfile profile, bool? runAsAdminOverride)
    {
        if (_isLaunching)
            return;
        _isLaunching = true;
        try
        {
            var result = _gameLauncher.Launch(profile, runAsAdminOverride);
            if (result.Success)
            {
                UpdateStatusBanner(LocalizationService.Format("Launched_0", profile.DisplayName));
                if (DataContext is MainViewModel vm)
                    _ = vm.NotifyGameLaunchedAsync(profile, result);
            }
            else if (!result.WasCancelled)
                UpdateStatusBanner(result.ErrorMessage ?? LocalizationService.Format("Could_not_launch_0", profile.DisplayName));
        }
        finally
        {
            _isLaunching = false;
        }
    }
}
