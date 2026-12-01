using System.Collections.ObjectModel;
using System.Collections.Specialized;
using System.ComponentModel;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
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
    private CancellationTokenSource? _artworkCts;
    private int _currentColumns = 5;
    private bool _isClosed;
    private bool _isLoadingSteamGridDbKey;
    private GameConfigWindow? _configurationWindow;

    public GamesWindow()
    {
        InitializeComponent();

        MaxHeight = Math.Max(440, SystemParameters.WorkArea.Height - 48);
        GameRowsControl.ItemsSource = _cardRows;

        Loaded += (_, _) =>
        {
            LoadSteamGridDbApiKey();
            UpdateResponsiveColumns();
            RebuildLibraryItems();
            StartArtworkLoadingIfVisible();
        };

        SizeChanged += (_, _) =>
        {
            if (UpdateResponsiveColumns())
                RebuildRowsOnly();
        };

        IsVisibleChanged += (_, _) =>
        {
            if (IsVisible)
            {
                LoadSteamGridDbApiKey();
                StartArtworkLoadingIfVisible();
            }
            else
            {
                FlushSteamGridDbApiKey();
                ReleaseArtworkAndCancelLoading();
            }
        };

        DataContextChanged += (_, _) => AttachViewModel(DataContext as MainViewModel);

        Closed += (_, _) =>
        {
            FlushSteamGridDbApiKey();
            _isClosed = true;
            _steamGridDbKeyDebouncer.Dispose();
            DetachViewModel();
            ReleaseArtworkAndCancelLoading();
            _artworkService.Dispose();
        };
    }

    private void AttachViewModel(MainViewModel? vm)
    {
        DetachViewModel();
        _viewModel = vm;
        if (_viewModel is null) return;

        _viewModel.PropertyChanged += ViewModel_PropertyChanged;
        _viewModel.GameProfiles.CollectionChanged += GameProfiles_CollectionChanged;
        _viewModel.GameFavoriteChanged += OnGameFavoriteChanged;
        RebuildLibraryItems();
        StartArtworkLoadingIfVisible();
    }

    private void DetachViewModel()
    {
        if (_viewModel is null) return;
        _viewModel.PropertyChanged -= ViewModel_PropertyChanged;
        _viewModel.GameProfiles.CollectionChanged -= GameProfiles_CollectionChanged;
        _viewModel.GameFavoriteChanged -= OnGameFavoriteChanged;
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
        StartArtworkLoadingIfVisible();
    }

    private void OnGameFavoriteChanged(GameProfile profile)
    {
        _allCardItems.FirstOrDefault(card => card.Profile.Id == profile.Id)?.RefreshFavorite();
        if (SortDropdown.SelectedIndex is (int)GameLibrarySort.Favorites)
            RebuildRowsOnly();
    }

    private void CardTitle_ToolTipOpening(object sender, ToolTipEventArgs e)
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

    private void ToggleFavorite_Click(object sender, RoutedEventArgs e)
    {
        e.Handled = true;
        if (sender is FrameworkElement { DataContext: GameCardItem card } &&
            _viewModel?.TryToggleGameFavorite(card.Profile) == false)
            UpdateStatusBanner(LocalizationService.Get("Could_not_save_game_favorite"));
    }

    private bool UpdateResponsiveColumns()
    {
        int nextColumns = ActualWidth >= 860 ? 5 : (ActualWidth >= 700 ? 4 : (ActualWidth >= 520 ? 3 : (ActualWidth >= 360 ? 2 : 1)));
        if (nextColumns == _currentColumns) return false;
        _currentColumns = nextColumns;
        return true;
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
        var sorted = GameCardItem.OrderBy(filtered, sort);

        var list = sorted.ToList();
        _cardRows.Clear();

        for (int i = 0; i < list.Count; i += _currentColumns)
        {
            int count = Math.Min(_currentColumns, list.Count - i);
            _cardRows.Add(new GameCardRow(list.GetRange(i, count), _currentColumns));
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

    private void StartArtworkLoadingIfVisible()
    {
        if (_isClosed || !IsVisible || _viewModel is null)
            return;

        CancelArtworkLoading();

        var itemsToLoad = _allCardItems.Where(i => !i.HasArtwork && !i.HasAppIcon).ToList();
        if (itemsToLoad.Count == 0)
            return;

        var cts = new CancellationTokenSource();
        _artworkCts = cts;
        CancellationToken token = cts.Token;

        var config = ConfigurationService.Instance.GetCurrent().Games ?? new GamesConfig();
        config = config.Clone();
        config.ArtworkCacheEnabled = true;
        int targetDecodeWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(this, 200, minWidth: 400);
        int iconDecodeWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(this, 48, minWidth: 48);

        _ = Task.Run(async () =>
        {
            using var gate = new SemaphoreSlim(4, 4);
            var tasks = itemsToLoad.Select(async item =>
            {
                await gate.WaitAsync(token).ConfigureAwait(false);
                try
                {
                    if (token.IsCancellationRequested) return;
                    string? path = await _artworkService.ResolveArtworkAsync(item.Profile, config, token).ConfigureAwait(false);
                    if (token.IsCancellationRequested || string.IsNullOrWhiteSpace(path)) return;

                    bool isIcon = path.EndsWith(".ico", StringComparison.OrdinalIgnoreCase);
                    if (!isIcon && GameArtworkService.IsLandscapeImageFile(path))
                        return;

                    var bitmap = ArtworkDecodeHelper.LoadFrozenBitmap(path, decodeWidth: isIcon ? iconDecodeWidth : targetDecodeWidth);
                    if (bitmap is null || token.IsCancellationRequested) return;

                    await Dispatcher.InvokeAsync(() =>
                    {
                        if (!token.IsCancellationRequested && !_isClosed && IsVisible)
                        {
                            item.Profile.CachedArtworkPath = path;
                            if (isIcon)
                                item.SetAppIcon(bitmap);
                            else
                                item.SetArtwork(bitmap);
                        }
                    });
                }
                catch (OperationCanceledException) { }
                catch (Exception ex)
                {
                    AppLogger.Error($"Game artwork load failed for {item.DisplayName}: {ex.Message}");
                }
                finally
                {
                    gate.Release();
                }
            });

            try
            {
                await Task.WhenAll(tasks).ConfigureAwait(false);
            }
            catch (OperationCanceledException) { }
        }, token);
    }

    private void CancelArtworkLoading()
    {
        try
        {
            _artworkCts?.Cancel();
            _artworkCts?.Dispose();
        }
        catch { }
        finally
        {
            _artworkCts = null;
        }
    }

    private void ReleaseArtworkAndCancelLoading()
    {
        CancelArtworkLoading();
        foreach (var item in _allCardItems)
            item.ClearArtwork();
    }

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

    private void LibrarySettings_Click(object sender, RoutedEventArgs e)
    {
        bool expand = !(Motion.GetIsExpanded(LibrarySettingsPanel) ?? (LibrarySettingsPanel.Visibility == Visibility.Visible));
        if (expand)
            LoadSteamGridDbApiKey();
        else
            FlushSteamGridDbApiKey();

        Motion.SetIsExpanded(LibrarySettingsPanel, expand);
    }

    private void LoadSteamGridDbApiKey()
    {
        _steamGridDbKeyDebouncer.Cancel();
        _isLoadingSteamGridDbKey = true;
        try
        {
            SteamGridDbApiKeyBox.Password = ConfigurationService.Instance.GetCurrent().Games?.SteamGridDbApiKey ?? string.Empty;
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
        if (_isClosed)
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
        string? currentKey = ConfigurationService.Instance.GetCurrent().Games?.SteamGridDbApiKey;
        string? normalizedCurrent = string.IsNullOrWhiteSpace(currentKey) ? null : currentKey.Trim();

        if (string.Equals(nextKey, normalizedCurrent, StringComparison.Ordinal))
            return;

        ConfigurationService.Instance.SetSteamGridDbApiKey(nextKey);
        if (nextKey is not null)
        {
            foreach (var item in _allCardItems)
            {
                if (!item.HasArtwork)
                    item.ClearArtwork();
            }
            StartArtworkLoadingIfVisible();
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
        }
    }

    private void ScanFolder_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel is null) return;
        var dialog = new GameDiscoveryDialog(GameDiscoveryMode.FolderScan, _viewModel) { Owner = this };
        if (dialog.ShowDialog() == true && dialog.SelectedProfiles.Count > 0)
        {
            int added = _viewModel.AddDiscoveredGameProfiles(dialog.SelectedProfiles);
            UpdateStatusBanner(LocalizationService.Format(added == 1 ? "Imported_Game_One" : "Imported_Games_Many", added));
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
            int added = _viewModel.AddDiscoveredGameProfiles(dialog.SelectedProfiles);
            UpdateStatusBanner(LocalizationService.Format(added == 1 ? "Imported_Game_One" : "Imported_Games_Many", added));
        }
    }

    private void ClearCache_Click(object sender, RoutedEventArgs e)
    {
        ReleaseArtworkAndCancelLoading();
        _artworkService.ClearCache();
        _viewModel?.ClearCachedArtworkPaths();
        StartArtworkLoadingIfVisible();
        UpdateStatusBanner(LocalizationService.Get("Artwork_cache_cleared"));
    }

    protected override void OnPreviewKeyDown(KeyEventArgs e)
    {
        base.OnPreviewKeyDown(e);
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
        GameCardItem? item = sender switch
        {
            Button { CommandParameter: GameCardItem buttonItem } => buttonItem,
            MenuItem { CommandParameter: GameCardItem menuItem } => menuItem,
            FrameworkElement { DataContext: GameCardItem dcItem } => dcItem,
            _ => null
        };
        if (item is not null)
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
                StartArtworkLoadingIfVisible();
            }
        }
    }

    private void CardArtwork_MouseLeftButtonUp(object sender, MouseButtonEventArgs e)
    {
        if (e.Handled)
            return;
        if (sender is FrameworkElement { DataContext: GameCardItem item })
        {
            e.Handled = true;
            LaunchProfile(item.Profile, runAsAdminOverride: null);
        }
    }

    private void LaunchCard_Click(object sender, RoutedEventArgs e)
    {
        e.Handled = true;
        if (sender is FrameworkElement { DataContext: GameCardItem item })
            LaunchProfile(item.Profile, runAsAdminOverride: null);
    }

    private async void LaunchProfile(GameProfile profile, bool? runAsAdminOverride)
    {
        var result = _gameLauncher.Launch(profile, runAsAdminOverride);
        if (result.Success)
        {
            UpdateStatusBanner(LocalizationService.Format("Launched_0", profile.DisplayName));
            if (DataContext is MainViewModel vm)
                await vm.NotifyGameLaunchedAsync(profile, result.ProcessId);
        }
        else if (!result.WasCancelled)
            UpdateStatusBanner(result.ErrorMessage ?? LocalizationService.Format("Could_not_launch_0", profile.DisplayName));
    }
}
