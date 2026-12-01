using System.Collections.ObjectModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Interop;
using System.Windows.Media;
using CommunityToolkit.Mvvm.ComponentModel;
using PreySense.Core.Games;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Frontend.Views;

public enum GameDiscoveryMode
{
    FolderScan,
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
    private const double DefaultDialogWidth = 620;
    private const double MinDialogWidth = 480;
    private readonly GameDiscoveryMode _mode;
    private readonly MainViewModel _viewModel;
    private readonly GameStorePlatform? _store;
    private readonly GameStoreDiscovery _storeDiscovery;
    private bool _hasCompletedDiscovery;
    private readonly ObservableCollection<string> _scanFolders = new();
    private readonly ObservableCollection<DiscoveryCandidateItem> _candidates = new();
    private CancellationTokenSource? _scanCts;
    private bool? _dialogChoice;

    public IReadOnlyList<GameProfile> SelectedProfiles { get; private set; } = Array.Empty<GameProfile>();

    public GameDiscoveryDialog(GameDiscoveryMode mode, MainViewModel viewModel, GameStorePlatform? store = null)
        : this(mode, viewModel, store, new GameStoreDiscovery()) { }

    internal GameDiscoveryDialog(GameDiscoveryMode mode, MainViewModel viewModel, GameStorePlatform? store,
        GameStoreDiscovery storeDiscovery)
    {
        _mode = mode;
        _store = store;
        _storeDiscovery = storeDiscovery;
        _viewModel = viewModel ?? throw new ArgumentNullException(nameof(viewModel));

        InitializeComponent();
        ClampWidthToWorkArea(this, VisualTreeHelper.GetDpi(this));
        SourceInitialized += (_, _) => ClampWidthToWorkArea(this, VisualTreeHelper.GetDpi(this));
        DpiChanged += (_, e) => ClampWidthToWorkArea(this, e.NewDpi);
        PreySense.Frontend.Services.WindowTransition.PrepareModal(this);

        FoldersListBox.ItemsSource = _scanFolders;
        CandidatesListBox.ItemsSource = _candidates;

        if (_mode == GameDiscoveryMode.FolderScan)
        {
            Title = Services.LocalizationService.WindowTitle("Scan_Folder");
            TitleBar.Title = Services.LocalizationService.Get("Scan_Folder");
            ConfirmButton.Content = Services.LocalizationService.Get("Add_Selected");
            FoldersPanel.Visibility = Visibility.Visible;
            foreach (string dir in _viewModel.ScanDirectories)
                _scanFolders.Add(dir);
            StatusText.Text = _scanFolders.Count == 0
                ? Services.LocalizationService.Get("Add_one_or_more_folders_to_scan_for_games")
                : Services.LocalizationService.Get("Click_Scan_Now_to_search_your_configured_folders");
        }
        else
        {
            string titleKey = _store is { } selected ? GameStoreLabels.Key(selected) : "Import_All_Stores";
            Title = Services.LocalizationService.WindowTitle(titleKey);
            TitleBar.Title = Services.LocalizationService.Get(titleKey);
            ConfirmButton.Content = Services.LocalizationService.Get("Import_Selected");
        }

        Loaded += async (_, _) =>
        {
            if (_mode == GameDiscoveryMode.StoreImport)
                await RunStoreImportAsync();
            else if (_scanFolders.Count > 0)
                await RunFolderScanAsync();
        };

        Closed += (_, _) => CancelActiveScan();
    }

    public new bool? ShowDialog()
    {
        using var _ = Services.AutoHideScope.Enter();
        _dialogChoice = null;
        // CenterOwner uses the initial width before SourceInitialized is raised.
        if (Owner is { } owner)
            ClampWidthToWorkArea(owner, VisualTreeHelper.GetDpi(owner));
        base.ShowDialog();
        return _dialogChoice;
    }

    private void AddFolder_Click(object sender, RoutedEventArgs e)
    {
        var picker = new Microsoft.Win32.OpenFolderDialog
        {
            Title = Services.LocalizationService.Get("Select_a_game_library_folder"),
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
        if (busy) _hasCompletedDiscovery = false;
        StatusText.Text = status;
        ScanProgressBar.Visibility = busy ? Visibility.Visible : Visibility.Collapsed;
        CancelScanButton.Visibility = busy ? Visibility.Visible : Visibility.Collapsed;
        ScanNowButton.IsEnabled = !busy;
        RefreshResultPresentation();
    }

    private async Task RunFolderScanAsync()
    {
        if (_scanFolders.Count == 0)
        {
            StatusText.Text = Services.LocalizationService.Get("Add_at_least_one_folder_before_scanning");
            return;
        }

        CancelActiveScan();
        var cts = new CancellationTokenSource();
        _scanCts = cts;

        _candidates.Clear();
        UpdateConfirmButton();
        SetBusyState(true, Services.LocalizationService.Format("Scanning_0_folders", _scanFolders.Count));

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
                        RuntimeExecutables = new List<string>()
                    }
                });
            }

            _hasCompletedDiscovery = true;
            SetBusyState(false, FormatFoundCount());
            UpdateConfirmButton();
        }
        catch (OperationCanceledException)
        {
            SetBusyState(false, Services.LocalizationService.Get("Scan_cancelled"));
        }
        catch (Exception ex)
        {
            SetBusyState(false, Services.LocalizationService.Format("Scan_failed_0", ex.Message));
        }
    }

    private string FormatFoundCount() => Services.LocalizationService.Format(
        _candidates.Count == 1 ? "Discovery_Found_One" : "Discovery_Found_Many",
        _candidates.Count, _candidates.Count(candidate => !candidate.AlreadyExists));

    private async Task RunStoreImportAsync()
    {
        CancelActiveScan();
        var cts = new CancellationTokenSource();
        _scanCts = cts;

        _candidates.Clear();
        SetBusyState(true, Services.LocalizationService.Get("Discovering_store_libraries"));
        UpdateConfirmButton();

        try
        {
            var result = await _storeDiscovery.DiscoverAsync(_store, cts.Token);
            if (cts.IsCancellationRequested) return;

            var existing = new GameImportIdentity(_viewModel.GameProfiles);
            var seen = new GameImportIdentity([]);
            foreach (var profile in result.Profiles.OrderBy(profile => GameStoreLabels.Get(profile.EffectiveStore), StringComparer.CurrentCultureIgnoreCase)
                         .ThenBy(profile => profile.DisplayName, StringComparer.CurrentCultureIgnoreCase))
            {
                if (string.IsNullOrWhiteSpace(profile.ExecutablePath) && string.IsNullOrWhiteSpace(profile.LaunchTarget))
                    continue;
                if (seen.Contains(profile)) continue;
                seen.Add(profile);
                bool alreadyExists = existing.Contains(profile);
                string store = GameStoreLabels.Get(profile.EffectiveStore);
                string? detail = string.IsNullOrWhiteSpace(profile.InstallDirectory) ? profile.LaunchTarget : profile.InstallDirectory;
                _candidates.Add(new DiscoveryCandidateItem
                {
                    DisplayName = profile.DisplayName,
                    Subtitle = string.IsNullOrWhiteSpace(detail) ? store : $"{store} • {detail}",
                    AlreadyExists = alreadyExists,
                    IsSelected = !alreadyExists,
                    ToProfile = profile.Copy
                });
            }

            _hasCompletedDiscovery = result.FailedStores.Count == 0;
            string status = _candidates.Count > 0 ? FormatFoundCount() : string.Empty;
            if (result.FailedStores.Count > 0)
            {
                var stores = result.FailedStores.Select(GameStoreLabels.Get);
                string warning = Services.LocalizationService.Format("Store_Import_Partial_Failure", string.Join(", ", stores));
                status = string.IsNullOrEmpty(status) ? warning : $"{status} {warning}";
            }
            SetBusyState(false, status);
            UpdateConfirmButton();
        }
        catch (OperationCanceledException)
        {
            SetBusyState(false, Services.LocalizationService.Get("Store_import_cancelled"));
        }
        catch (Exception ex)
        {
            SetBusyState(false, Services.LocalizationService.Format("Store_import_failed_0", ex.Message));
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
        bool isImport = _mode == GameDiscoveryMode.StoreImport;
        ConfirmButton.Content = count > 0
            ? Services.LocalizationService.Format(isImport ? "Import_Selected_0" : "Add_Selected_0", count)
            : Services.LocalizationService.Get(isImport ? "Import_Selected" : "Add_Selected");
        ConfirmButton.IsEnabled = count > 0;
        RefreshResultPresentation();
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

    private void ClampWidthToWorkArea(Window monitorWindow, DpiScale dpi)
    {
        double workAreaWidth = GetWorkAreaWidthDip(monitorWindow, dpi);
        double targetWidth = Math.Min(workAreaWidth, Math.Clamp(workAreaWidth - 16, 200, DefaultDialogWidth));
        MinWidth = Math.Min(MinDialogWidth, targetWidth);
        MaxWidth = targetWidth;
        Width = targetWidth;
    }

    private static double GetWorkAreaWidthDip(Window monitorWindow, DpiScale dpi)
    {
        IntPtr hwnd = new WindowInteropHelper(monitorWindow).Handle;
        if (hwnd != IntPtr.Zero)
        {
            IntPtr monitor = MonitorFromWindow(hwnd, MonitorDefaultToNearest);
            var info = new MonitorInfo { cbSize = Marshal.SizeOf<MonitorInfo>() };
            if (monitor != IntPtr.Zero && GetMonitorInfo(monitor, ref info))
                return (info.rcWork.Right - info.rcWork.Left) / dpi.DpiScaleX;
        }

        return SystemParameters.WorkArea.Width;
    }

    private const uint MonitorDefaultToNearest = 2;

    [StructLayout(LayoutKind.Sequential)]
    private struct RectNative
    {
        public int Left, Top, Right, Bottom;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MonitorInfo
    {
        public int cbSize;
        public RectNative rcMonitor;
        public RectNative rcWork;
        public uint dwFlags;
    }

    [DllImport("user32.dll")] private static extern IntPtr MonitorFromWindow(IntPtr hwnd, uint dwFlags);
    [DllImport("user32.dll", CharSet = CharSet.Auto)] private static extern bool GetMonitorInfo(IntPtr hMonitor, ref MonitorInfo lpmi);
}
