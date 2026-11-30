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
    private readonly GameArtworkService _artworkService = new();
    private readonly GameLauncher _gameLauncher = new();
    private readonly ObservableCollection<GameCardRow> _cardRows = new();
    private readonly List<GameCardItem> _allCardItems = new();
    private MainViewModel? _viewModel;
    private CancellationTokenSource? _artworkCts;
    private int _currentColumns = 3;
    private bool _isClosed;

    public GamesWindow()
    {
        InitializeComponent();

        MaxHeight = Math.Max(440, SystemParameters.WorkArea.Height - 48);
        GameRowsControl.ItemsSource = _cardRows;

        Loaded += (_, _) =>
        {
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
                SyncActiveSessionBadges();
                StartArtworkLoadingIfVisible();
            }
            else
            {
                ReleaseArtworkAndCancelLoading();
            }
        };

        DataContextChanged += (_, _) => AttachViewModel(DataContext as MainViewModel);

        Closed += (_, _) =>
        {
            _isClosed = true;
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
        RebuildLibraryItems();
        StartArtworkLoadingIfVisible();
    }

    private void DetachViewModel()
    {
        if (_viewModel is null) return;
        _viewModel.PropertyChanged -= ViewModel_PropertyChanged;
        _viewModel.GameProfiles.CollectionChanged -= GameProfiles_CollectionChanged;
        _viewModel = null;
    }

    private void ViewModel_PropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(MainViewModel.GameModeStatus))
        {
            SyncActiveSessionBadges();
            UpdateStatusBanner(_viewModel?.GameModeStatus);
        }
    }

    private void GameProfiles_CollectionChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        RebuildLibraryItems();
        StartArtworkLoadingIfVisible();
    }

    private bool UpdateResponsiveColumns()
    {
        int nextColumns = ActualWidth >= 720 ? 3 : (ActualWidth >= 480 ? 2 : 1);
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

        SyncActiveSessionBadges();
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

        IOrderedEnumerable<GameCardItem> sorted = sortIndex switch
        {
            1 => filtered.OrderBy(i => i.Profile.PowerMode).ThenBy(i => i.DisplayName, StringComparer.OrdinalIgnoreCase),
            2 => filtered.OrderByDescending(i => i.IsSteamGame).ThenBy(i => i.DisplayName, StringComparer.OrdinalIgnoreCase),
            _ => filtered.OrderBy(i => i.DisplayName, StringComparer.OrdinalIgnoreCase)
        };

        var list = sorted.ToList();
        _cardRows.Clear();

        for (int i = 0; i < list.Count; i += _currentColumns)
        {
            int count = Math.Min(_currentColumns, list.Count - i);
            _cardRows.Add(new GameCardRow(list.GetRange(i, count), _currentColumns));
        }

        int totalCount = _allCardItems.Count;
        LibraryCountText.Text = string.IsNullOrEmpty(query)
            ? $"{totalCount} {(totalCount == 1 ? "game" : "games")}"
            : $"{list.Count} of {totalCount}";

        if (list.Count == 0)
        {
            EmptyLibraryPanel.Visibility = Visibility.Visible;
            EmptyLibraryTitle.Text = totalCount == 0 ? "No games in your library" : "No matching games";
            EmptyLibrarySubtitle.Text = totalCount == 0
                ? "Add a game executable, scan a folder, or import your Steam library to get started."
                : "Try a different search term or clear your search filter.";
        }
        else
        {
            EmptyLibraryPanel.Visibility = Visibility.Collapsed;
        }
    }

    private void SyncActiveSessionBadges()
    {
        string activeName = _viewModel?.GameModeStatus?.Trim() ?? string.Empty;
        foreach (var item in _allCardItems)
        {
            bool active = !string.IsNullOrEmpty(activeName) &&
                          string.Equals(item.Profile.DisplayName, activeName, StringComparison.OrdinalIgnoreCase);
            item.IsActiveSession = active;
        }
    }

    private void StartArtworkLoadingIfVisible()
    {
        if (_isClosed || !IsVisible || _viewModel is null)
            return;

        CancelArtworkLoading();

        var itemsToLoad = _allCardItems.Where(i => !i.HasArtwork).ToList();
        if (itemsToLoad.Count == 0)
            return;

        var cts = new CancellationTokenSource();
        _artworkCts = cts;
        CancellationToken token = cts.Token;

        var config = ConfigurationService.Instance.GetCurrent().Games ?? new GamesConfig();
        config = config.Clone();
        config.ArtworkCacheEnabled = true;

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

                    var bitmap = ArtworkDecodeHelper.LoadFrozenBitmap(path, decodeWidth: 320);
                    if (bitmap is null || token.IsCancellationRequested) return;

                    await Dispatcher.InvokeAsync(() =>
                    {
                        if (!token.IsCancellationRequested && !_isClosed && IsVisible)
                            item.SetArtwork(bitmap);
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

    private void AddGame_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel is null) return;
        bool prev = App.SuppressAutoHide;
        App.SuppressAutoHide = true;
        try
        {
            var picker = new Microsoft.Win32.OpenFileDialog
            {
                Title = LocalizationService.Translate("Select a game executable"),
                Filter = "Executable (*.exe)|*.exe",
                CheckFileExists = true
            };
            if (picker.ShowDialog(this) != true) return;
            var added = _viewModel.AddGameProfilePath(picker.FileName);
            if (added is not null)
                UpdateStatusBanner($"Added {added.DisplayName}.");
        }
        finally
        {
            App.SuppressAutoHide = prev;
        }
    }

    private void ScanFolder_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel is null) return;
        var dialog = new GameDiscoveryDialog(GameDiscoveryMode.FolderScan, _viewModel) { Owner = this };
        if (dialog.ShowDialog() == true && dialog.SelectedProfiles.Count > 0)
        {
            int added = _viewModel.AddDiscoveredGameProfiles(dialog.SelectedProfiles);
            UpdateStatusBanner($"Added {added} game(s) from folder scan.");
        }
    }

    private void ImportSteam_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel is null) return;
        var dialog = new GameDiscoveryDialog(GameDiscoveryMode.SteamImport, _viewModel) { Owner = this };
        if (dialog.ShowDialog() == true && dialog.SelectedProfiles.Count > 0)
        {
            int added = _viewModel.AddDiscoveredGameProfiles(dialog.SelectedProfiles);
            UpdateStatusBanner($"Imported {added} Steam game(s).");
        }
    }

    private void ImportStores_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel is null) return;
        var dialog = new GameDiscoveryDialog(GameDiscoveryMode.StoreImport, _viewModel) { Owner = this };
        if (dialog.ShowDialog() == true && dialog.SelectedProfiles.Count > 0)
        {
            int added = _viewModel.AddDiscoveredGameProfiles(dialog.SelectedProfiles);
            UpdateStatusBanner($"Imported {added} store game(s).");
        }
    }

    private void ClearCache_Click(object sender, RoutedEventArgs e)
    {
        ReleaseArtworkAndCancelLoading();
        _artworkService.ClearCache();
        _viewModel?.ClearCachedArtworkPaths();
        StartArtworkLoadingIfVisible();
        UpdateStatusBanner("Artwork cache cleared.");
    }

    private void SearchBox_TextChanged(object sender, TextChangedEventArgs e)
    {
        ClearSearchButton.Visibility = string.IsNullOrEmpty(SearchBox.Text) ? Visibility.Collapsed : Visibility.Visible;
        RebuildRowsOnly();
    }

    private void ClearSearch_Click(object sender, RoutedEventArgs e)
    {
        SearchBox.Text = string.Empty;
        SearchBox.Focus();
    }

    private void SortDropdown_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (IsLoaded)
            RebuildRowsOnly();
    }

    private void GameCard_Click(object sender, MouseButtonEventArgs e)
    {
        if (sender is FrameworkElement { DataContext: GameCardItem item })
            OpenConfigForCard(item);
    }

    private void OpenConfigForCard(GameCardItem item)
    {
        if (_viewModel is null) return;
        _viewModel.SelectedGameProfile = item.Profile;

        bool prev = App.SuppressAutoHide;
        App.SuppressAutoHide = true;
        try
        {
            var configWindow = new GameConfigWindow(_viewModel, item.Profile) { Owner = this };
            configWindow.ShowDialog();
            if (configWindow.WasRemoved || configWindow.WasModified)
            {
                RebuildLibraryItems();
                StartArtworkLoadingIfVisible();
            }
        }
        finally
        {
            App.SuppressAutoHide = prev;
        }
    }

    private void LaunchCard_Click(object sender, RoutedEventArgs e)
    {
        e.Handled = true;
        if (sender is FrameworkElement { DataContext: GameCardItem item })
            LaunchProfile(item.Profile, runAsAdminOverride: null);
    }

    private void CardMoreActions_Click(object sender, RoutedEventArgs e)
    {
        e.Handled = true;
        if (sender is not Button btn) return;

        FrameworkElement? current = btn;
        while (current is not null && current.ContextMenu is null)
            current = VisualTreeHelperParent(current);

        if (current?.ContextMenu is { } menu)
        {
            menu.PlacementTarget = btn;
            menu.DataContext = btn.DataContext;
            menu.IsOpen = true;
        }
    }

    private static FrameworkElement? VisualTreeHelperParent(DependencyObject obj)
        => System.Windows.Media.VisualTreeHelper.GetParent(obj) as FrameworkElement;

    private GameCardItem? GetContextCardItem(object sender)
    {
        if (sender is MenuItem { DataContext: GameCardItem direct })
            return direct;
        if (sender is MenuItem menuItem && menuItem.Parent is ContextMenu { PlacementTarget: FrameworkElement target } &&
            target.DataContext is GameCardItem targetItem)
            return targetItem;
        return null;
    }

    private void ContextLaunch_Click(object sender, RoutedEventArgs e)
    {
        if (GetContextCardItem(sender) is { } item)
            LaunchProfile(item.Profile, runAsAdminOverride: null);
    }

    private void ContextLaunchAdmin_Click(object sender, RoutedEventArgs e)
    {
        if (GetContextCardItem(sender) is { } item)
            LaunchProfile(item.Profile, runAsAdminOverride: true);
    }

    private void ContextConfigure_Click(object sender, RoutedEventArgs e)
    {
        if (GetContextCardItem(sender) is { } item)
            OpenConfigForCard(item);
    }

    private void ContextToggleEnabled_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel is null || GetContextCardItem(sender) is not { } item) return;
        var edited = item.Profile.Copy();
        edited.Enabled = !edited.Enabled;
        if (_viewModel.SaveEditedGameProfile(item.Profile, edited, out string error))
        {
            RebuildLibraryItems();
            StartArtworkLoadingIfVisible();
        }
        else
        {
            UpdateStatusBanner(error);
        }
    }

    private void ContextRemove_Click(object sender, RoutedEventArgs e)
    {
        if (_viewModel is null || GetContextCardItem(sender) is not { } item) return;
        var confirm = new CustomModalDialog
        {
            Owner = this,
            HeaderSubtitle = "Remove Game",
            Message = $"Remove '{item.DisplayName}' from your PreySense game library?",
            ConfirmText = "Remove",
            CancelText = "Cancel",
            ShowCancelButton = true
        };
        if (confirm.ShowDialog() == true)
            _viewModel.RemoveGameProfile(item.Profile);
    }

    private void LaunchProfile(GameProfile profile, bool? runAsAdminOverride)
    {
        var result = _gameLauncher.Launch(profile, runAsAdminOverride);
        if (result.Success)
            UpdateStatusBanner($"Launched {profile.DisplayName}.");
        else if (!result.WasCancelled)
            UpdateStatusBanner(result.ErrorMessage ?? $"Could not launch {profile.DisplayName}.");
    }
}
