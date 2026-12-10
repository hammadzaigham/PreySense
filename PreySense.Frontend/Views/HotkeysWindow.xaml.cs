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
            // Items live in SettingDropdownRow's namescope, so address them by index.
            if (ModeKeySelector.Items.Count == 3 &&
                ModeKeySelector.Items[1] is ComboBoxItem turboItem &&
                ModeKeySelector.Items[2] is ComboBoxItem performanceItem)
            {
                performanceItem.IsEnabled = DataContext is not MainViewModel model || model.IsModeSupported(0x04);
                turboItem.IsEnabled = DataContext is not MainViewModel turboModel || turboModel.IsModeSupported(0x05);
            }
            foreach (var row in _rows)
            {
                var shortcut = general.Hotkeys.Get(row.Action);
                row.CanEdit = HotkeyConfig.PowerMode(row.Action) is not byte mode ||
                    DataContext is not MainViewModel vm || vm.IsModeSupported(mode);
                row.PredatorIndex = general.Hotkeys.PredatorNumber(row.Action) - 1;
                row.HasShortcut = shortcut is not null;
                row.Display = row == _recording ? LocalizationService.Get("Hotkey_Record") :
                    shortcut ?? "+ Add shortcut";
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
            HotkeyAction? owner = shortcut is { } candidate
                ? ConfigurationService.Instance.GetCurrent().General.Hotkeys.FindConflict(row.Action, candidate) : null;
            if (owner is { } prior && MessageBox.Show(this,
                    LocalizationService.Format("Hotkey_Reassign_0", _rows.First(r => r.Action == prior).Label),
                    LocalizationService.Get("Hotkeys"), MessageBoxButton.YesNo, MessageBoxImage.Question) != MessageBoxResult.Yes)
                return;
            if (Main?.TrySetHotkey(row.Action, shortcut, owner) != true)
                ShowStatus("Hotkey_Unavailable");
            RefreshRows();
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not save keyboard shortcut: {ex.Message}");
            ShowStatus("Settings_Save_Failed");
        }
    }

    private void Predator_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_syncing || sender is not ComboBox { DataContext: ShortcutRow row } combo ||
            !row.IsPredatorMode || !row.CanEdit || combo.SelectedIndex is < 0 or > 4 ||
            combo.SelectedIndex == row.PredatorIndex) return;
        int number = combo.SelectedIndex + 1;
        CancelCapture();
        try
        {
            ConfigurationService.Instance.Update(cfg =>
                cfg.General.Hotkeys = cfg.General.Hotkeys.ReassignPredatorNumber(row.Action, number));
            ShowStatus();
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not save Predator shortcut: {ex.Message}");
            ShowStatus("Settings_Save_Failed");
        }
        RefreshRows();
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
        if (_syncing || ModeKeySelector.SelectedIndex is < 0 or > 2) return;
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
        public bool IsPredatorMode => HotkeyConfig.PowerMode(Action).HasValue;
        private static readonly IReadOnlyList<string> Choices =
            Array.AsReadOnly(new[] { "1", "2", "3", "4", "5" });
        public IReadOnlyList<string> PredatorOptions => Choices;
        private int _predatorIndex = -1;
        public int PredatorIndex { get => _predatorIndex; set => SetProperty(ref _predatorIndex, value); }
        private string _display = string.Empty, _tooltip = string.Empty;
        private bool _canEdit = true, _hasShortcut;
        public string Display { get => _display; set => SetProperty(ref _display, value); }
        public string Tooltip { get => _tooltip; set => SetProperty(ref _tooltip, value); }
        public bool CanEdit { get => _canEdit; set => SetProperty(ref _canEdit, value); }
        public bool HasShortcut { get => _hasShortcut; set => SetProperty(ref _hasShortcut, value); }
    }
}
