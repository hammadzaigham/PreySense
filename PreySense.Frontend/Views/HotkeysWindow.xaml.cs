using System.Windows;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Views;

public partial class HotkeysWindow : Window
{
    public HotkeysWindow()
    {
        InitializeComponent();
        ShortcutInput.Text = ConfigurationService.Instance.GetCurrent().General.OverlayHotkey ?? string.Empty;
        if (ShortcutInput.Text.Length > 0 && Application.Current.MainWindow is MainWindow { IsOverlayHotkeyRegistered: false })
            StatusText.Text = LocalizationService.Get("Hotkey_Unavailable");
    }

    private void Reset_Click(object sender, RoutedEventArgs e)
    {
        ShortcutInput.Clear();
        Apply_Click(sender, e);
    }

    private void Apply_Click(object sender, RoutedEventArgs e)
    {
        KeyboardShortcut? shortcut = null;
        if (!string.IsNullOrWhiteSpace(ShortcutInput.Text))
        {
            if (!KeyboardShortcut.TryParse(ShortcutInput.Text, out var parsed))
            {
                StatusText.Text = LocalizationService.Get("Hotkey_Invalid");
                return;
            }
            shortcut = parsed;
        }
        try
        {
            if (Application.Current.MainWindow is not MainWindow main || !main.TrySetOverlayHotkey(shortcut))
            {
                StatusText.Text = LocalizationService.Get("Hotkey_Unavailable");
                return;
            }
            Close();
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not save overlay shortcut: {ex.Message}");
            StatusText.Text = LocalizationService.Get("Settings_Save_Failed");
        }
    }
}
