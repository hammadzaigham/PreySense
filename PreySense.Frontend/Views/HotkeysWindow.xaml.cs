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
    private bool _recordingPredator;
    private int _captureGeneration;
    private bool _syncing = true;
    private ApplicationHotkeys? Hotkeys => (Application.Current?.MainWindow as MainWindow)?.Hotkeys;

    public HotkeysWindow()
    {
        InitializeComponent();
        _rows = new[]
        {
            new ShortcutRow(HotkeyAction.Dashboard, "Hotkey_Dashboard", "Predator"),
            new ShortcutRow(HotkeyAction.Games, "Games"),
            new ShortcutRow(HotkeyAction.Overlay, "Overlay"),
            new ShortcutRow(HotkeyAction.Eco, "Eco"),
            new ShortcutRow(HotkeyAction.Quiet, "Quiet"),
            new ShortcutRow(HotkeyAction.Balanced, "Balanced"),
            new ShortcutRow(HotkeyAction.Performance, "Performance"),
            new ShortcutRow(HotkeyAction.Turbo, "Turbo"),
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
        var general = ConfigurationService.Instance.GetGeneralSettings();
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
                string? predatorKey = KeyboardShortcut.KeyName(general.Hotkeys.PredatorKeys.Get(row.Action));
                row.PredatorTooltip = predatorKey is null ? string.Empty : $"Predator + {predatorKey}";
                row.PredatorDisplay = row == _recording && _recordingPredator
                    ? LocalizationService.Get("Hotkey_Record_Key") : predatorKey ?? string.Empty;
                row.HasShortcut = shortcut is not null;
                row.Display = row == _recording && !_recordingPredator ? LocalizationService.Get("Hotkey_Record") :
                    shortcut ?? LocalizationService.Get("Hotkey_Add");
                row.Tooltip = shortcut is not null && Hotkeys is { } hotkeys && !hotkeys.IsRegistered(row.Action)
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
        Hotkeys?.EndCapture();
        _recording = null;
        RefreshRows();
    }

    private void Record_Click(object sender, RoutedEventArgs e) => BeginCapture(sender, predator: false);

    private void RecordPredator_Click(object sender, RoutedEventArgs e) => BeginCapture(sender, predator: true);

    private void BeginCapture(object sender, bool predator)
    {
        if (sender is not Button { DataContext: ShortcutRow row } || !row.CanEdit) return;
        bool cancel = ReferenceEquals(row, _recording) && predator == _recordingPredator;
        CancelCapture();
        ShowStatus();
        if (cancel) return;
        _recording = row;
        _recordingPredator = predator;
        int generation = ++_captureGeneration;
        if (Hotkeys?.BeginCapture(predator, shortcut => CompleteCapture(row, generation, shortcut)) != true)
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
        bool predator = _recordingPredator;
        CancelCapture();
        if (predator)
        {
            SetPredatorShortcut(row, shortcut.VirtualKey);
            return;
        }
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
                ? ConfigurationService.Instance.GetGeneralSettings().Hotkeys.FindConflict(row.Action, candidate) : null;
            if (owner is { } prior && MessageBox.Show(this,
                    LocalizationService.Format("Hotkey_Reassign_0", _rows.First(r => r.Action == prior).Label),
                    LocalizationService.Get("Hotkeys"), MessageBoxButton.YesNo, MessageBoxImage.Question) != MessageBoxResult.Yes)
                return;
            if (Hotkeys?.TrySet(row.Action, shortcut, owner) != true)
                ShowStatus("Hotkey_Unavailable");
            RefreshRows();
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not save keyboard shortcut: {ex.Message}");
            ShowStatus("Settings_Save_Failed");
        }
    }

    private void SetPredatorShortcut(ShortcutRow row, uint key)
    {
        if (!row.CanEdit || !row.HasPredatorChord) return;
        try
        {
            ConfigurationService.Instance.Update(cfg =>
            {
                var hotkeys = cfg.General.Hotkeys;
                cfg.General.Hotkeys = hotkeys with { PredatorKeys = hotkeys.PredatorKeys.Reassign(row.Action, key) };
            });
            Hotkeys?.RefreshBindings();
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
        try { Hotkeys?.Reset(); RefreshRows(); }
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

    internal sealed class ShortcutRow(HotkeyAction action, string labelKey, string fixedShortcut = "") : ObservableObject
    {
        public HotkeyAction Action { get; } = action;
        public string Label { get; } = LocalizationService.Get(labelKey);
        public string FixedShortcut { get; } = fixedShortcut;
        public bool HasPredatorChord => Action is not (HotkeyAction.Dashboard or HotkeyAction.ModeKey);
        private string _predatorDisplay = string.Empty, _predatorTooltip = string.Empty;
        public string PredatorDisplay { get => _predatorDisplay; set => SetProperty(ref _predatorDisplay, value); }
        public string PredatorTooltip { get => _predatorTooltip; set => SetProperty(ref _predatorTooltip, value); }
        private string _display = string.Empty, _tooltip = string.Empty;
        private bool _canEdit = true, _hasShortcut;
        public string Display { get => _display; set => SetProperty(ref _display, value); }
        public string Tooltip { get => _tooltip; set => SetProperty(ref _tooltip, value); }
        public bool CanEdit { get => _canEdit; set => SetProperty(ref _canEdit, value); }
        public bool HasShortcut { get => _hasShortcut; set => SetProperty(ref _hasShortcut, value); }
    }
}
