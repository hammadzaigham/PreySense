using System;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using PreySense.Frontend.Services;
using PreySense.Frontend.Views;

namespace PreySense.Frontend.Controls.Lighting;

public partial class LightingProfilesPanel : UserControl
{
    private ILightingEditorHost? _host;
    private Func<string, LightingProfileData>? _captureProfile;
    private Action<LightingProfileData>? _applyProfile;
    private string? _activeProfileName;

    public LightingProfilesPanel()
    {
        InitializeComponent();
        UpdateSelectionState();
    }

    public void Initialize(ILightingEditorHost host, Func<string, LightingProfileData> captureProfile, Action<LightingProfileData> applyProfile)
    {
        if (_host != null)
            _host.ProfilesChanged -= OnProfilesChanged;
        _host = host;
        _captureProfile = captureProfile;
        _applyProfile = applyProfile;
        _host.ProfilesChanged += OnProfilesChanged;
        RefreshList();
    }

    private void OnProfilesChanged(object? sender, EventArgs e) => RefreshList();

    public void RefreshList()
    {
        if (_host is null) return;
        string? prev = ComboProfiles.SelectedItem as string;
        var names = _host.ListProfiles();
        ComboProfiles.ItemsSource = names;
        if (prev != null && names.Contains(prev))
            ComboProfiles.SelectedItem = prev;
        else if (_activeProfileName != null && names.Contains(_activeProfileName))
            ComboProfiles.SelectedItem = _activeProfileName;
        else if (names.Count > 0 && ComboProfiles.SelectedIndex < 0)
            ComboProfiles.SelectedIndex = 0;

        if (_activeProfileName != null && !names.Any(n => string.Equals(n, _activeProfileName, StringComparison.OrdinalIgnoreCase)))
            _activeProfileName = null;

        UpdateSelectionState();
    }

    private void UpdateSelectionState()
    {
        bool hasSelection = ComboProfiles.SelectedItem is string;
        BtnLoadProfile.IsEnabled = hasSelection;
        if (MenuRenameProfile != null)
            MenuRenameProfile.IsEnabled = hasSelection;
        if (MenuDeleteProfile != null)
            MenuDeleteProfile.IsEnabled = hasSelection;
    }

    private void ComboProfiles_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        UpdateSelectionState();
    }

    private void BtnLoadProfile_Click(object sender, RoutedEventArgs e)
    {
        if (_host is null || ComboProfiles.SelectedItem is not string name) return;
        var profile = _host.LoadProfile(name);
        if (profile is null)
        {
            ShowFeedback(LocalizationService.Format("Lighting_Profile_Load_Failed_0", name), isError: true);
            return;
        }
        _activeProfileName = profile.Name;
        _applyProfile?.Invoke(profile);
        ShowFeedback(LocalizationService.Format("Lighting_Profile_Loaded_0", name), isError: false);
    }

    private void BtnSaveProfile_Click(object sender, RoutedEventArgs e)
    {
        if (_host is null || _captureProfile is null) return;

        if (ComboProfiles.SelectedItem is string selectedName)
        {
            if (string.Equals(_activeProfileName, selectedName, StringComparison.OrdinalIgnoreCase))
            {
                SaveNamedProfile(selectedName);
                return;
            }

            if (ConfirmOverwrite(selectedName))
                SaveNamedProfile(selectedName);
            return;
        }

        SaveAsNewProfile(initialName: string.Empty);
    }

    private void BtnProfileMenu_Click(object sender, RoutedEventArgs e)
    {
        if (BtnProfileMenu.ContextMenu is null) return;
        UpdateSelectionState();
        BtnProfileMenu.ContextMenu.PlacementTarget = BtnProfileMenu;
        BtnProfileMenu.ContextMenu.Placement = PlacementMode.Bottom;
        BtnProfileMenu.ContextMenu.IsOpen = true;
    }

    private void MenuSaveAsProfile_Click(object sender, RoutedEventArgs e)
    {
        string initial = ComboProfiles.SelectedItem as string ?? _activeProfileName ?? string.Empty;
        SaveAsNewProfile(initial);
    }

    private void MenuRenameProfile_Click(object sender, RoutedEventArgs e)
    {
        if (_host is null || ComboProfiles.SelectedItem is not string oldName) return;
        string? newName = PromptForProfileName(
            LocalizationService.Get("Lighting_Anim_Rename"),
            LocalizationService.Get("Lighting_Profile_Name_Placeholder"),
            oldName);
        if (newName is null) return;

        string trimmed = newName.Trim();
        if (string.IsNullOrEmpty(trimmed))
        {
            ShowFeedback(LocalizationService.Get("Lighting_Profile_Name_Required"), isError: true);
            return;
        }

        if (string.Equals(oldName, trimmed, StringComparison.Ordinal))
            return;

        var existing = _host.ListProfiles();
        string? conflicting = existing.FirstOrDefault(n =>
            !string.Equals(n, oldName, StringComparison.OrdinalIgnoreCase)
            && string.Equals(n, trimmed, StringComparison.OrdinalIgnoreCase));
        if (conflicting != null && !ConfirmOverwrite(conflicting))
            return;

        var source = _host.LoadProfile(oldName);
        if (source is null)
        {
            ShowFeedback(LocalizationService.Format("Lighting_Profile_Load_Failed_0", oldName), isError: true);
            return;
        }

        var renamed = new LightingProfileData
        {
            Name = trimmed,
            Effect = source.Effect,
            Color = source.Color,
            Color2 = source.Color2,
            Speed = source.Speed,
            AutoColor = source.AutoColor,
            Overlay = source.Overlay,
            Brightness = source.Brightness,
            Keys = new System.Collections.Generic.Dictionary<string, string>(source.Keys, StringComparer.OrdinalIgnoreCase),
            Animation = source.Animation
        };

        // Preserve ProfileStore safety & case-only/sanitized-name collision behavior:
        // only delete the old file when it maps to a distinct sanitized filename.
        bool sameSafeStem = string.Equals(SanitizeSafeStem(oldName), SanitizeSafeStem(trimmed), StringComparison.OrdinalIgnoreCase);
        if (!sameSafeStem)
        {
            _host.SaveProfile(renamed);
            _host.DeleteProfile(oldName);
        }
        else
        {
            if (!string.Equals(oldName, trimmed, StringComparison.OrdinalIgnoreCase))
                _host.DeleteProfile(oldName);
            _host.SaveProfile(renamed);
        }

        if (string.Equals(_activeProfileName, oldName, StringComparison.OrdinalIgnoreCase))
            _activeProfileName = trimmed;

        RefreshList();
        ComboProfiles.SelectedItem = trimmed;
        ShowFeedback(LocalizationService.Format("Lighting_Profile_Saved_0", trimmed), isError: false);
    }

    private void MenuDeleteProfile_Click(object sender, RoutedEventArgs e)
    {
        if (_host is null || ComboProfiles.SelectedItem is not string name) return;

        var confirm = new CustomModalDialog
        {
            Owner = Window.GetWindow(this),
            HeaderSubtitle = LocalizationService.Get("Lighting_Confirm_Delete"),
            Message = $"{LocalizationService.Get("Delete")} \"{name}\"?",
            ConfirmText = LocalizationService.Get("Delete"),
            CancelText = LocalizationService.Get("Cancel"),
            IsDestructiveConfirm = true
        };
        if (confirm.ShowDialog() != true)
            return;

        _host.DeleteProfile(name);
        if (string.Equals(_activeProfileName, name, StringComparison.OrdinalIgnoreCase))
            _activeProfileName = null;
        RefreshList();
        ShowFeedback(LocalizationService.Format("Lighting_Profile_Deleted_0", name), isError: false);
    }

    private void SaveAsNewProfile(string initialName)
    {
        if (_host is null || _captureProfile is null) return;
        string? entered = PromptForProfileName(
            LocalizationService.Get("Lighting_Save_As"),
            LocalizationService.Get("Lighting_Profile_Name_Placeholder"),
            initialName);
        if (entered is null) return;

        string name = entered.Trim();
        if (string.IsNullOrEmpty(name))
        {
            ShowFeedback(LocalizationService.Get("Lighting_Profile_Name_Required"), isError: true);
            return;
        }

        var existing = _host.ListProfiles();
        string? conflict = existing.FirstOrDefault(n => string.Equals(n, name, StringComparison.OrdinalIgnoreCase));
        if (conflict != null && !ConfirmOverwrite(conflict))
            return;

        SaveNamedProfile(name);
    }

    private void SaveNamedProfile(string name)
    {
        if (_host is null || _captureProfile is null) return;
        var profile = _captureProfile(name);
        _host.SaveProfile(profile);
        _activeProfileName = name;
        RefreshList();
        ComboProfiles.SelectedItem = name;
        ShowFeedback(LocalizationService.Format("Lighting_Profile_Saved_0", name), isError: false);
    }

    private bool ConfirmOverwrite(string profileName)
    {
        var dialog = new CustomModalDialog
        {
            Owner = Window.GetWindow(this),
            HeaderSubtitle = LocalizationService.Get("Profile"),
            Message = $"{LocalizationService.Get("Save")} \"{profileName}\"?",
            ConfirmText = LocalizationService.Get("Save"),
            CancelText = LocalizationService.Get("Cancel")
        };
        return dialog.ShowDialog() == true;
    }

    private string? PromptForProfileName(string title, string placeholder, string initialValue)
    {
        var dialog = new ProfileNameDialog(title, placeholder, initialValue)
        {
            Owner = Window.GetWindow(this)
        };
        return dialog.ShowDialog() == true ? dialog.EnteredText : null;
    }

    private static string SanitizeSafeStem(string name)
    {
        char[] invalid = Path.GetInvalidFileNameChars();
        string safe = new(name.Trim().Select(ch => Array.IndexOf(invalid, ch) >= 0 ? '_' : ch).ToArray());
        if (safe.Length == 0 || safe is "." or ".." || IsReservedWindowsDeviceName(safe))
            safe = "_" + safe;
        return safe;
    }

    private static bool IsReservedWindowsDeviceName(string name)
    {
        int dot = name.IndexOf('.');
        ReadOnlySpan<char> stem = dot >= 0 ? name.AsSpan(0, dot) : name.AsSpan();
        return stem.Equals("CON", StringComparison.OrdinalIgnoreCase)
            || stem.Equals("PRN", StringComparison.OrdinalIgnoreCase)
            || stem.Equals("AUX", StringComparison.OrdinalIgnoreCase)
            || stem.Equals("NUL", StringComparison.OrdinalIgnoreCase)
            || (stem.Length == 4
                && (stem.StartsWith("COM", StringComparison.OrdinalIgnoreCase)
                    || stem.StartsWith("LPT", StringComparison.OrdinalIgnoreCase))
                && stem[3] is >= '1' and <= '9');
    }

    private void ShowFeedback(string message, bool isError)
    {
        TextProfileFeedback.Text = message;
        TextProfileFeedback.SetResourceReference(TextBlock.ForegroundProperty, isError ? "WarningTextBrush" : "AccentBrush");
        TextProfileFeedback.Visibility = Visibility.Visible;
    }

    private sealed class ProfileNameDialog : Window
    {
        private readonly TextBox _inputBox;
        private bool? _result;

        public string EnteredText => _inputBox.Text ?? string.Empty;

        public ProfileNameDialog(string subtitle, string placeholder, string initialValue)
        {
            Title = "PreySense";
            Width = 400;
            SizeToContent = SizeToContent.Height;
            ResizeMode = ResizeMode.NoResize;
            ShowInTaskbar = false;
            WindowStartupLocation = WindowStartupLocation.CenterOwner;

            if (TryFindResource("AppWindowRenderingStyle") is Style renderingStyle)
                Style = renderingStyle;
            SetResourceReference(ForegroundProperty, "TextPrimaryBrush");
            if (TryFindResource("AppFontFamily") is FontFamily ff)
                FontFamily = ff;

            var shell = new Border();
            if (TryFindResource("AppWindowShellStyle") is Style shellStyle)
                shell.Style = shellStyle;

            var rootGrid = new Grid();
            rootGrid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            rootGrid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
            rootGrid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });

            var titleBar = new WindowTitleBar { Subtitle = subtitle };
            titleBar.CloseClick += (_, _) => { _result = null; Close(); };
            Grid.SetRow(titleBar, 0);
            rootGrid.Children.Add(titleBar);

            var contentStack = new StackPanel
            {
                Margin = TryFindResource("WindowContentMargin") is Thickness m ? m : new Thickness(14, 8, 14, 12)
            };
            var promptLabel = new TextBlock
            {
                Text = placeholder,
                Margin = new Thickness(0, 2, 0, 8)
            };
            if (TryFindResource("SettingLabelStyle") is Style labelStyle)
                promptLabel.Style = labelStyle;

            _inputBox = new TextBox
            {
                Height = 34,
                Text = initialValue ?? string.Empty,
                Tag = placeholder
            };
            if (TryFindResource("RoundedTextBoxStyle") is Style boxStyle)
                _inputBox.Style = boxStyle;
            _inputBox.KeyDown += (_, e) =>
            {
                if (e.Key == Key.Enter)
                {
                    _result = true;
                    Close();
                    e.Handled = true;
                }
                else if (e.Key == Key.Escape)
                {
                    _result = false;
                    Close();
                    e.Handled = true;
                }
            };

            contentStack.Children.Add(promptLabel);
            contentStack.Children.Add(_inputBox);
            Grid.SetRow(contentStack, 1);
            rootGrid.Children.Add(contentStack);

            var footerBorder = new Border();
            if (TryFindResource("WindowFooterSurfaceStyle") is Style footerStyle)
                footerBorder.Style = footerStyle;

            var footerGrid = new System.Windows.Controls.Primitives.UniformGrid { Columns = 2, Rows = 1 };
            if (TryFindResource("WindowFooterPanelStyle") is Style footerPanelStyle)
                footerGrid.Style = footerPanelStyle;

            var cancelBtn = new Button { Content = LocalizationService.Get("Cancel") };
            if (TryFindResource("WindowFooterButtonStyle") is Style footerBtnStyle)
                cancelBtn.Style = footerBtnStyle;
            cancelBtn.Click += (_, _) => { _result = false; Close(); };

            var okBtn = new Button { Content = LocalizationService.Get("OK") };
            if (TryFindResource("PrimaryButtonStyle") is Style primaryStyle)
                okBtn.Style = primaryStyle;
            okBtn.Click += (_, _) => { _result = true; Close(); };

            footerGrid.Children.Add(cancelBtn);
            footerGrid.Children.Add(okBtn);
            footerBorder.Child = footerGrid;
            Grid.SetRow(footerBorder, 2);
            rootGrid.Children.Add(footerBorder);

            shell.Child = rootGrid;
            Content = shell;

            WindowTransition.PrepareModal(this);
            Loaded += (_, _) =>
            {
                _inputBox.Focus();
                _inputBox.SelectAll();
            };
        }

        public new bool? ShowDialog()
        {
            using var _ = AutoHideScope.Enter();
            if (Owner is null)
                WindowStartupLocation = WindowStartupLocation.CenterScreen;
            _result = null;
            base.ShowDialog();
            return _result;
        }
    }
}
