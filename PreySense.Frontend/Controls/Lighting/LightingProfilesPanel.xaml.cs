using System;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Controls.Lighting;

public partial class LightingProfilesPanel : UserControl
{
    private ILightingEditorHost? _host;
    private Func<string, LightingProfileData>? _captureProfile;
    private Action<LightingProfileData>? _applyProfile;

    public LightingProfilesPanel()
    {
        InitializeComponent();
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
        else if (names.Count > 0 && ComboProfiles.SelectedIndex < 0)
            ComboProfiles.SelectedIndex = 0;

        bool hasSelection = ComboProfiles.SelectedItem is string;
        BtnLoadProfile.IsEnabled = hasSelection;
        BtnDeleteProfile.IsEnabled = hasSelection;
    }

    private void ComboProfiles_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        bool hasSelection = ComboProfiles.SelectedItem is string;
        BtnLoadProfile.IsEnabled = hasSelection;
        BtnDeleteProfile.IsEnabled = hasSelection;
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
        BoxProfileName.Text = profile.Name;
        _applyProfile?.Invoke(profile);
        ShowFeedback(LocalizationService.Format("Lighting_Profile_Loaded_0", name), isError: false);
    }

    private void BtnDeleteProfile_Click(object sender, RoutedEventArgs e)
    {
        if (_host is null || ComboProfiles.SelectedItem is not string name) return;
        _host.DeleteProfile(name);
        RefreshList();
        ShowFeedback(LocalizationService.Format("Lighting_Profile_Deleted_0", name), isError: false);
    }

    private void BoxProfileName_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter) { SaveCurrentProfile(); e.Handled = true; }
    }

    private void BtnSaveProfile_Click(object sender, RoutedEventArgs e) => SaveCurrentProfile();

    private void SaveCurrentProfile()
    {
        if (_host is null || _captureProfile is null) return;
        string name = BoxProfileName.Text?.Trim() ?? string.Empty;
        if (string.IsNullOrEmpty(name))
        {
            ShowFeedback(LocalizationService.Get("Lighting_Profile_Name_Required"), isError: true);
            return;
        }
        var profile = _captureProfile(name);
        _host.SaveProfile(profile);
        RefreshList();
        ComboProfiles.SelectedItem = name;
        ShowFeedback(LocalizationService.Format("Lighting_Profile_Saved_0", name), isError: false);
    }

    private void ShowFeedback(string message, bool isError)
    {
        TextProfileFeedback.Text = message;
        TextProfileFeedback.SetResourceReference(TextBlock.ForegroundProperty, isError ? "WarningTextBrush" : "AccentBrush");
        TextProfileFeedback.Visibility = Visibility.Visible;
    }
}
