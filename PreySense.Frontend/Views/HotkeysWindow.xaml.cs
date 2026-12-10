using System.Windows;
using System.Windows.Controls;
using CommunityToolkit.Mvvm.ComponentModel;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;

namespace PreySense.Frontend.Views;

public partial class HotkeysWindow : Window
{
    private readonly ShortcutRow[] _rows;
    private ShortcutRow? _recording;
    private int _captureGeneration;
    private bool _syncing = true;
    private MainWindow? Main => Application.Current?.MainWindow as MainWindow;

    public HotkeysWindow()
    {
        InitializeComponent();
        _rows = new[]
        {
            new ShortcutRow(HotkeyAction.Dashboard, "Hotkey_Dashboard", "Predator"),
            new ShortcutRow(HotkeyAction.Games, "Games", "Predator + G"),
            new ShortcutRow(HotkeyAction.Overlay, "Overlay", "Predator + R"),
            new ShortcutRow(HotkeyAction.Eco, "Eco", "Predator + 1"),
            new ShortcutRow(HotkeyAction.Quiet, "Quiet", "Predator + 2"),
            new ShortcutRow(HotkeyAction.Balanced, "Balanced", "Predator + 3"),
            new ShortcutRow(HotkeyAction.Performance, "Performance", "Predator + 4"),
            new ShortcutRow(HotkeyAction.Turbo, "Turbo", "Predator + 5"),
            new ShortcutRow(HotkeyAction.ModeKey, "Mode_Key", LocalizationService.Get("Chassis_Key"))
        };
        ShortcutRows.ItemsSource = _rows;
        RefreshRows();
        DataContextChanged += (_, _) => RefreshRows();
        Deactivated += (_, _) => CancelCapture();
        IsVisibleChanged += (_, _) => { if (!IsVisible) CancelCapture(); };
        Closed += (_, _) => CancelCapture();
    }

    private void RefreshRows()
    {
        var general = ConfigurationService.Instance.GetCurrent().General;
        _syncing = true;
        try
        {
            ModeKeySelector.SelectedIndex = (int)general.ModeKeyBehavior;
            foreach (var row in _rows)
            {
                var shortcut = general.Hotkeys.Get(row.Action);
                row.CanEdit = HotkeyConfig.PowerMode(row.Action) is not byte mode ||
                    DataContext is not MainViewModel vm || vm.IsModeSupported(mode);
                row.HasShortcut = shortcut is not null;
                row.Display = row == _recording ? LocalizationService.Get("Hotkey_Record") :
                    shortcut ?? LocalizationService.Get("None");
                row.Tooltip = shortcut is not null && Main is { } main && !main.IsHotkeyRegistered(row.Action)
                    ? LocalizationService.Get("Hotkey_Unavailable") : LocalizationService.Get("Hotkey_Record");
            }
        }
        finally { _syncing = false; }
    }

    private void ShowStatus(string? key = null)
    {
        StatusText.Text = key is null ? string.Empty : LocalizationService.Get(key);
        StatusText.Visibility = key is null ? Visibility.Collapsed : Visibility.Visible;
    }

    private void CancelCapture()
    {
        if (_recording is null) return;
        ++_captureGeneration;
        Main?.EndHotkeyCapture();
        _recording = null;
        RefreshRows();
    }

    private void Record_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button { DataContext: ShortcutRow row } || !row.CanEdit) return;
        bool cancel = ReferenceEquals(row, _recording);
        CancelCapture();
        ShowStatus();
        if (cancel) return;
        _recording = row;
        int generation = ++_captureGeneration;
        if (Main?.BeginHotkeyCapture(shortcut => CompleteCapture(row, generation, shortcut)) != true)
        {
            CancelCapture();
            ShowStatus("Hotkey_Unavailable");
            return;
        }
        RefreshRows();
    }

    private void CompleteCapture(ShortcutRow row, int generation, KeyboardShortcut shortcut)
    {
        if (generation != _captureGeneration || !ReferenceEquals(row, _recording)) return;
        CancelCapture();
        if (shortcut.Modifiers == 0 && shortcut.VirtualKey == 0x1B) return;
        if (!shortcut.IsValid)
        {
            ShowStatus("Hotkey_Invalid");
            return;
        }
        SetShortcut(row, shortcut);
    }

    private void Clear_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button { DataContext: ShortcutRow row }) return;
        CancelCapture();
        SetShortcut(row, null);
    }

    private void SetShortcut(ShortcutRow row, KeyboardShortcut? shortcut)
    {
        ShowStatus();
        try
        {
            if (shortcut is { } candidate && ConfigurationService.Instance.GetCurrent().General.Hotkeys.HasConflict(row.Action, candidate))
                ShowStatus("Hotkey_Conflict");
            else if (Main?.TrySetHotkey(row.Action, shortcut) != true)
                ShowStatus("Hotkey_Unavailable");
            RefreshRows();
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not save keyboard shortcut: {ex.Message}");
            ShowStatus("Settings_Save_Failed");
        }
    }

    private void Reset_Click(object sender, RoutedEventArgs e)
    {
        CancelCapture();
        ShowStatus();
        try { Main?.ResetHotkeys(); RefreshRows(); }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not reset keyboard shortcuts: {ex.Message}");
            ShowStatus("Settings_Save_Failed");
        }
    }

    private void ModeKey_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_syncing || ModeKeySelector.SelectedIndex is < 0 or > 1) return;
        var behavior = (ModeKeyBehavior)ModeKeySelector.SelectedIndex;
        CancelCapture();
        try
        {
            ConfigurationService.Instance.Update(cfg => cfg.General.ModeKeyBehavior = behavior);
            RefreshRows();
            ShowStatus();
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not save Mode Key behavior: {ex.Message}");
            RefreshRows();
            ShowStatus("Settings_Save_Failed");
        }
    }

    internal sealed class ShortcutRow(HotkeyAction action, string labelKey, string defaultShortcut) : ObservableObject
    {
        public HotkeyAction Action { get; } = action;
        public string Label { get; } = LocalizationService.Get(labelKey);
        public string DefaultShortcut { get; } = defaultShortcut;
        private string _display = string.Empty, _tooltip = string.Empty;
        private bool _canEdit = true, _hasShortcut;
        public string Display { get => _display; set => SetProperty(ref _display, value); }
        public string Tooltip { get => _tooltip; set => SetProperty(ref _tooltip, value); }
        public bool CanEdit { get => _canEdit; set => SetProperty(ref _canEdit, value); }
        public bool HasShortcut { get => _hasShortcut; set => SetProperty(ref _hasShortcut, value); }
    }
}
