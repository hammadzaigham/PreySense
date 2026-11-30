using System.Collections.ObjectModel;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using CommunityToolkit.Mvvm.ComponentModel;
using PreySense.Core.Games;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Frontend.Views;

public enum GameDiscoveryMode
{
    FolderScan,
    SteamImport,
    StoreImport
}

public sealed partial class DiscoveryCandidateItem : ObservableObject
{
    [ObservableProperty]
    private bool _isSelected;

    public string DisplayName { get; init; } = string.Empty;
    public string Subtitle { get; init; } = string.Empty;
    public bool AlreadyExists { get; init; }
    public Func<GameProfile> ToProfile { get; init; } = () => new GameProfile();
}

public partial class GameDiscoveryDialog : Window
{
    private readonly GameDiscoveryMode _mode;
    private readonly MainViewModel _viewModel;
    private readonly ObservableCollection<string> _scanFolders = new();
    private readonly ObservableCollection<DiscoveryCandidateItem> _candidates = new();
    private CancellationTokenSource? _scanCts;
    private bool? _dialogChoice;

    public IReadOnlyList<GameProfile> SelectedProfiles { get; private set; } = Array.Empty<GameProfile>();

    public GameDiscoveryDialog(GameDiscoveryMode mode, MainViewModel viewModel)
    {
        _mode = mode;
        _viewModel = viewModel ?? throw new ArgumentNullException(nameof(viewModel));

        InitializeComponent();

        FoldersListBox.ItemsSource = _scanFolders;
        CandidatesListBox.ItemsSource = _candidates;

        if (_mode == GameDiscoveryMode.FolderScan)
        {
            Title = "PreySense • Scan Folder";
            TitleBar.Title = "Scan Folder";
            ConfirmButton.Content = "Add Selected";
            FoldersPanel.Visibility = Visibility.Visible;
            foreach (string dir in _viewModel.ScanDirectories)
                _scanFolders.Add(dir);
            StatusText.Text = _scanFolders.Count == 0
                ? "Add one or more folders to scan for games."
                : "Click Scan Now to search your configured folders.";
        }
        else if (_mode == GameDiscoveryMode.StoreImport)
        {
            Title = "PreySense • Import Stores";
            TitleBar.Title = "Import Epic / GOG / Xbox";
            ConfirmButton.Content = "Import Selected";
            FoldersPanel.Visibility = Visibility.Collapsed;
        }
        else
        {
            Title = "PreySense • Import Steam";
            TitleBar.Title = "Import Steam Library";
            ConfirmButton.Content = "Import Selected";
            FoldersPanel.Visibility = Visibility.Collapsed;
        }

        Loaded += async (_, _) =>
        {
            if (_mode == GameDiscoveryMode.SteamImport)
                await RunSteamImportAsync();
            else if (_mode == GameDiscoveryMode.StoreImport)
                await RunStoreImportAsync();
            else if (_scanFolders.Count > 0)
                await RunFolderScanAsync();
        };

        Closed += (_, _) => CancelActiveScan();
    }

    public new bool? ShowDialog()
    {
        bool previousSuppression = App.SuppressAutoHide;
        App.SuppressAutoHide = true;
        try
        {
            _dialogChoice = null;
            base.ShowDialog();
            return _dialogChoice;
        }
        finally
        {
            App.SuppressAutoHide = previousSuppression;
        }
    }

    private void AddFolder_Click(object sender, RoutedEventArgs e)
    {
        var picker = new Microsoft.Win32.OpenFolderDialog
        {
            Title = "Select a game library folder",
            Multiselect = false
        };
        if (picker.ShowDialog(this) != true || string.IsNullOrWhiteSpace(picker.FolderName))
            return;

        string folder = Path.GetFullPath(picker.FolderName);
        if (!_scanFolders.Any(f => string.Equals(f, folder, StringComparison.OrdinalIgnoreCase)))
        {
            _scanFolders.Add(folder);
            _viewModel.UpdateScanDirectories(_scanFolders);
        }
    }

    private void RemoveFolder_Click(object sender, RoutedEventArgs e)
    {
        if (FoldersListBox.SelectedItem is string folder)
        {
            _scanFolders.Remove(folder);
            _viewModel.UpdateScanDirectories(_scanFolders);
        }
    }

    private void FoldersListBox_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        RemoveFolderButton.IsEnabled = FoldersListBox.SelectedItem is string;
    }

    private async void ScanNow_Click(object sender, RoutedEventArgs e)
    {
        await RunFolderScanAsync();
    }

    private void CancelScan_Click(object sender, RoutedEventArgs e)
    {
        CancelActiveScan();
    }

    private void CancelActiveScan()
    {
        try
        {
            _scanCts?.Cancel();
            _scanCts?.Dispose();
        }
        catch { }
        finally
        {
            _scanCts = null;
        }
    }

    private void SetBusyState(bool busy, string status)
    {
        StatusText.Text = status;
        ScanProgressBar.Visibility = busy ? Visibility.Visible : Visibility.Collapsed;
        CancelScanButton.Visibility = busy ? Visibility.Visible : Visibility.Collapsed;
        ScanNowButton.IsEnabled = !busy;
    }

    private async Task RunFolderScanAsync()
    {
        if (_scanFolders.Count == 0)
        {
            StatusText.Text = "Add at least one folder before scanning.";
            return;
        }

        CancelActiveScan();
        var cts = new CancellationTokenSource();
        _scanCts = cts;

        _candidates.Clear();
        EmptyResultsText.Visibility = Visibility.Collapsed;
        UpdateConfirmButton();
        SetBusyState(true, $"Scanning {_scanFolders.Count} folder(s)...");

        try
        {
            var scanner = new GameDirectoryScanner();
            var existing = _viewModel.GameProfiles.ToArray();
            var found = await scanner.ScanAsync(_scanFolders.ToArray(), existing, maxDepth: 4, cts.Token);

            if (cts.IsCancellationRequested) return;

            foreach (var candidate in found)
            {
                _candidates.Add(new DiscoveryCandidateItem
                {
                    DisplayName = candidate.DisplayName,
                    Subtitle = candidate.PrimaryExecutablePath,
                    AlreadyExists = candidate.AlreadyExists,
                    IsSelected = !candidate.AlreadyExists,
                    ToProfile = () => new GameProfile
                    {
                        DisplayName = candidate.DisplayName,
                        ExecutablePath = candidate.PrimaryExecutablePath,
                        InstallDirectory = candidate.InstallDirectory,
                        WorkingDirectory = candidate.WorkingDirectory,
                        RuntimeExecutables = candidate.ExecutablePaths.ToList()
                    }
                });
            }

            EmptyResultsText.Visibility = _candidates.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
            int newCount = _candidates.Count(c => !c.AlreadyExists);
            SetBusyState(false, $"Found {_candidates.Count} game(s) ({newCount} new).");
            UpdateConfirmButton();
        }
        catch (OperationCanceledException)
        {
            SetBusyState(false, "Scan cancelled.");
        }
        catch (Exception ex)
        {
            SetBusyState(false, $"Scan failed: {ex.Message}");
        }
    }

    private async Task RunSteamImportAsync()
    {
        CancelActiveScan();
        var cts = new CancellationTokenSource();
        _scanCts = cts;

        _candidates.Clear();
        EmptyResultsText.Visibility = Visibility.Collapsed;
        UpdateConfirmButton();
        SetBusyState(true, "Discovering Steam library...");

        try
        {
            var importer = new SteamLibraryImporter();
            var existing = _viewModel.GameProfiles.ToArray();
            var entries = await importer.ImportInstalledGamesAsync(steamPathOverride: null, existing, cts.Token);

            if (cts.IsCancellationRequested) return;

            foreach (var entry in entries)
            {
                _candidates.Add(new DiscoveryCandidateItem
                {
                    DisplayName = entry.Name,
                    Subtitle = $"AppID {entry.SteamAppId} • {entry.InstallDirectory}",
                    AlreadyExists = entry.AlreadyExists,
                    IsSelected = !entry.AlreadyExists,
                    ToProfile = entry.ToGameProfile
                });
            }

            if (_candidates.Count == 0)
            {
                EmptyResultsText.Text = "No installed Steam games found.";
                EmptyResultsText.Visibility = Visibility.Visible;
            }

            int newCount = _candidates.Count(c => !c.AlreadyExists);
            SetBusyState(false, $"Found {_candidates.Count} Steam game(s) ({newCount} new).");
            UpdateConfirmButton();
        }
        catch (OperationCanceledException)
        {
            SetBusyState(false, "Steam import cancelled.");
        }
        catch (Exception ex)
        {
            SetBusyState(false, $"Steam import failed: {ex.Message}");
        }
    }

    private async Task RunStoreImportAsync()
    {
        CancelActiveScan();
        var cts = new CancellationTokenSource();
        _scanCts = cts;

        _candidates.Clear();
        EmptyResultsText.Visibility = Visibility.Collapsed;
        UpdateConfirmButton();
        SetBusyState(true, "Discovering Epic, GOG, and Xbox libraries...");

        try
        {
            var existing = _viewModel.GameProfiles.ToArray();
            var epicTask = new EpicLibraryImporter().ImportInstalledGamesAsync(null, existing, cts.Token);
            var gogTask = new GogLibraryImporter().ImportInstalledGamesAsync(existing, cts.Token);
            var xboxTask = new XboxLibraryImporter().ImportInstalledGamesAsync(null, existing, cts.Token);

            IReadOnlyList<StoreGameEntry>[] batches = await Task.WhenAll(epicTask, gogTask, xboxTask);
            if (cts.IsCancellationRequested) return;

            var entries = batches
                .SelectMany(b => b)
                .OrderBy(e => e.Platform)
                .ThenBy(e => e.Name, StringComparer.OrdinalIgnoreCase);

            foreach (var entry in entries)
            {
                string platformLabel = entry.Platform switch
                {
                    GameStorePlatform.Epic => "Epic Games",
                    GameStorePlatform.Gog => "GOG",
                    GameStorePlatform.Xbox => "Xbox / MS Store",
                    _ => entry.Platform.ToString()
                };
                string detail = !string.IsNullOrWhiteSpace(entry.InstallDirectory)
                    ? entry.InstallDirectory
                    : entry.LaunchTarget;

                _candidates.Add(new DiscoveryCandidateItem
                {
                    DisplayName = entry.Name,
                    Subtitle = $"{platformLabel} • {detail}",
                    AlreadyExists = entry.AlreadyExists,
                    IsSelected = !entry.AlreadyExists,
                    ToProfile = entry.ToGameProfile
                });
            }

            if (_candidates.Count == 0)
            {
                EmptyResultsText.Text = "No installed Epic, GOG, or Xbox games found.";
                EmptyResultsText.Visibility = Visibility.Visible;
            }

            int newCount = _candidates.Count(c => !c.AlreadyExists);
            SetBusyState(false, $"Found {_candidates.Count} store game(s) ({newCount} new).");
            UpdateConfirmButton();
        }
        catch (OperationCanceledException)
        {
            SetBusyState(false, "Store import cancelled.");
        }
        catch (Exception ex)
        {
            SetBusyState(false, $"Store import failed: {ex.Message}");
        }
    }

    private void CandidateCheck_Changed(object sender, RoutedEventArgs e) => UpdateConfirmButton();

    private void SelectNew_Click(object sender, RoutedEventArgs e)
    {
        foreach (var item in _candidates)
            item.IsSelected = !item.AlreadyExists;
        UpdateConfirmButton();
    }

    private void DeselectAll_Click(object sender, RoutedEventArgs e)
    {
        foreach (var item in _candidates)
            item.IsSelected = false;
        UpdateConfirmButton();
    }

    private void UpdateConfirmButton()
    {
        int count = _candidates.Count(c => c.IsSelected);
        string verb = _mode is GameDiscoveryMode.SteamImport or GameDiscoveryMode.StoreImport
            ? "Import Selected"
            : "Add Selected";
        ConfirmButton.Content = count > 0 ? $"{verb} ({count})" : verb;
        ConfirmButton.IsEnabled = count > 0;
    }

    private void ConfirmButton_Click(object sender, RoutedEventArgs e)
    {
        SelectedProfiles = _candidates
            .Where(c => c.IsSelected)
            .Select(c => c.ToProfile())
            .ToList();
        _dialogChoice = true;
        Close();
    }

    private void CloseButton_Click(object sender, RoutedEventArgs e)
    {
        _dialogChoice = false;
        Close();
    }
}
