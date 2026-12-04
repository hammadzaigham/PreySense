using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using PreySense.Frontend.Controls;
using PreySense.Mode;

namespace PreySense.Frontend.Views
{
    public partial class SettingsWindow : Window
    {
        private bool _openingTuningSettings;
        private bool _syncingPreferences;
        private DiagnosticsWindow? _diagnosticsWindow;

        public SettingsWindow()
        {
            InitializeComponent();
            Controls.ThemeChoices.ConfigureApplication(ThemeSelector);
            Services.UpdateCheckService.StateChanged += OnUpdateStateChanged;
            Closed += (_, _) =>
            {
                Services.UpdateCheckService.StateChanged -= OnUpdateStateChanged;
                DataContext = null;
            };
            // First show fires Loaded and IsVisibleChanged; refresh only from visibility so the
            // startup-task probe is not started twice on a cold Settings open.
            IsVisibleChanged += async (_, _) =>
            {
                if (!IsVisible) return;
                SyncPreferences();
                if (DataContext is ViewModels.MainViewModel vm)
                    await vm.RefreshStartupPreferenceAsync();
            };
            DataContextChanged += (_, _) => SyncPreferences();
            SyncPreferences();
        }

        private void SyncPreferences()
        {
            _syncingPreferences = true;
            try
            {
                UpdateUsbChargingLabel();
                LanguageSelector.SelectedIndex = Services.LocalizationService.LanguageIndex;
                SyncUpdateCheckFrequencySelection();
                ApplyLocalizedUpdateLabels();
                SyncWindowsPowerModes();
            }
            finally
            {
                _syncingPreferences = false;
            }
        }

        private void SyncWindowsPowerModes()
        {
            var tuning = PreySense.Core.Configuration.ConfigurationService.Instance.GetCurrent().Tuning;
            string[] choices =
            [
                Loc("Windows_Power_Efficiency", "Best power efficiency"),
                Loc("Balanced", "Balanced"),
                Loc("Windows_Power_Performance", "Best performance"),
                Loc("Windows_Power_Unchanged", "Don't change")
            ];
            foreach (var row in new[] { PowerModeEco, PowerModeQuiet, PowerModeBalanced, PowerModePerformance, PowerModeTurbo })
            {
                byte mode = Convert.ToByte((string)row.Tag, 16);
                row.Visibility = DataContext is ViewModels.MainViewModel vm && !vm.IsModeSupported(mode)
                    ? Visibility.Collapsed : Visibility.Visible;
                row.ItemsSource = choices;
                row.SelectedIndex = (int)WindowsPowerPolicy.Resolve(tuning, mode);
            }
        }

        private async void WindowsPowerMode_SelectionChanged(object sender, SelectionChangedEventArgs e)
        {
            if (_syncingPreferences || sender is not SettingDropdownRow { Tag: string tag } ||
                e.AddedItems.Count != 1)
                return;
            byte mode = Convert.ToByte(tag, 16);
            if (e.AddedItems[0] is not string choice || sender is not SettingDropdownRow { ItemsSource: string[] choices })
                return;
            int index = Array.IndexOf(choices, choice);
            if (index < 0)
                return;
            var selection = (WindowsPowerMode)index;
            PreySense.Core.Configuration.ConfigurationService.Instance.Update(config =>
            {
                if (WindowsPowerPolicy.SettingsFor(config.Tuning, mode) is { } settings)
                    settings.WindowsPowerMode = selection;
            });
            if (DataContext is ViewModels.MainViewModel vm)
                await vm.ApplyWindowsPowerPolicyAsync(mode);
        }

        private void SyncUpdateCheckFrequencySelection()
        {
            string targetTag = Services.UpdateCheckService.GetUpdateCheckFrequency().ToString();
            for (int i = 0; i < UpdateCheckFrequencySelector.Items.Count; i++)
            {
                if (UpdateCheckFrequencySelector.Items[i] is ComboBoxItem item &&
                    string.Equals(item.Tag as string, targetTag, StringComparison.Ordinal))
                {
                    UpdateCheckFrequencySelector.SelectedIndex = i;
                    return;
                }
            }
            UpdateCheckFrequencySelector.SelectedIndex = 1; // Daily default
        }

        private void OnUpdateStateChanged(object? sender, EventArgs e)
        {
            if (Dispatcher.HasShutdownStarted) return;
            if (Dispatcher.CheckAccess())
                ApplyLocalizedUpdateLabels();
            else
                _ = Dispatcher.InvokeAsync(ApplyLocalizedUpdateLabels);
        }

        private void ApplyLocalizedUpdateLabels()
        {
            bool available = Services.UpdateCheckService.IsUpdateAvailable;
            TextCheckUpdates.Text = available
                ? Loc("Update_Available", "Update Available")
                : Loc("Check_for_Updates", "Check for Updates");
            BtnCheckUpdates.SetResourceReference(BackgroundProperty, available ? "ControlSelectedBrush" : "ButtonRaisedBgBrush");
            BtnCheckUpdates.SetResourceReference(ForegroundProperty, available ? "AccentBrush" : "TextPrimaryBrush");
            TextSettingsQuit.Text = Loc("Quit_PreySense", "Quit PreySense");
        }

        private static string Loc(string key, string fallback)
        {
            string value = Services.LocalizationService.Get(key);
            return string.Equals(value, key, StringComparison.Ordinal) ? fallback : value;
        }

        private void CheckUpdatesButton_Click(object sender, RoutedEventArgs e)
        {
            bool opened = Services.UpdateCheckService.ShowUpdateWindow(this);
            if (opened && Services.UpdateCheckService.State is (Services.UpdateState.Idle or Services.UpdateState.UpToDate or Services.UpdateState.Failed or Services.UpdateState.Cancelled))
                _ = Services.UpdateCheckService.CheckNowAsync(userInitiated: true);
        }

        private void QuitButton_Click(object sender, RoutedEventArgs e)
        {
            (Owner as MainWindow ?? Application.Current.MainWindow as MainWindow)?.QuitApplication();
        }

        private void DiagnosticsButton_Click(object sender, RoutedEventArgs e)
        {
            if (_diagnosticsWindow is { IsLoaded: true } existing)
            {
                existing.DataContext = DataContext;
                if (existing.WindowState == WindowState.Minimized)
                    existing.WindowState = WindowState.Normal;
                existing.Activate();
                return;
            }

            var win = new DiagnosticsWindow
            {
                Owner = this,
                DataContext = DataContext
            };
            win.Closed += (_, _) =>
            {
                if (ReferenceEquals(_diagnosticsWindow, win))
                    _diagnosticsWindow = null;
            };
            _diagnosticsWindow = win;
            win.Show();
        }

        private void BtnOpenTuningSettings_Click(object sender, RoutedEventArgs e)
        {
            if (_openingTuningSettings || DataContext is not ViewModels.MainViewModel vm || !vm.IsHardwareTuningEnabled) return;
            _openingTuningSettings = true;
            try
            {
                if (!IsLoaded || !IsVisible || !vm.IsHardwareTuningEnabled) return;
                new TuningSettingsWindow { Owner = this, DataContext = vm }.ShowDialog();
            }
            catch (System.Exception ex) { PreySense.AppLogger.Error($"Could not open tuning settings: {ex}"); }
            finally { _openingTuningSettings = false; }
        }

        private void BtnOpenLightingModeSettings_Click(object sender, RoutedEventArgs e)
        {
            if (DataContext is not ViewModels.MainViewModel vm) return;
            new LightingSettingsWindow { Owner = this, DataContext = vm }.ShowDialog();
        }

        private void BtnOpenFanSettings_Click(object sender, RoutedEventArgs e)
        {
            if (DataContext is not ViewModels.MainViewModel vm) return;
            new FanSettingsWindow { Owner = this, DataContext = vm }.ShowDialog();
        }

        private void UsbCharging_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
        {
            UpdateUsbChargingLabel(e.NewValue);
        }

        private async void UsbCharging_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
        {
            UpdateUsbChargingLabel();
            if (IsLoaded)
                await CommitUsbChargingSafelyAsync();
        }

        private void UpdateUsbChargingLabel() => UpdateUsbChargingLabel(UsbChargingSlider.Value);

        private void UpdateUsbChargingLabel(double value)
        {
            UsbChargingSlider.ValueText = value == 0
                ? Services.LocalizationService.Get("Disabled") : $"{value:0}%";
        }

        private async System.Threading.Tasks.Task CommitUsbChargingSafelyAsync()
        {
            try
            {
                await CommitUsbChargingAsync();
            }
            catch (System.Exception ex)
            {
                PreySense.AppLogger.Error($"Could not apply USB charging cutoff: {ex}");
            }
        }

        private async System.Threading.Tasks.Task CommitUsbChargingAsync()
        {
            if (DataContext is ViewModels.MainViewModel vm)
                await vm.SetUsbChargingAsync((int)UsbChargingSlider.Value);
        }

        private void LanguageSelector_SelectionChanged(object sender, SelectionChangedEventArgs e)
        {
            if (_syncingPreferences) return;
            if (LanguageSelector.SelectedItem is ComboBoxItem item && item.Tag is string language)
            {
                Services.LocalizationService.SetLanguage(language);
                Controls.ThemeChoices.ConfigureApplication(ThemeSelector);
                ApplyLocalizedUpdateLabels();
                UpdateUsbChargingLabel();
            }
        }

        private void UpdateCheckFrequencySelector_SelectionChanged(object sender, SelectionChangedEventArgs e)
        {
            if (_syncingPreferences) return;
            if (UpdateCheckFrequencySelector.SelectedItem is ComboBoxItem item &&
                item.Tag is string raw &&
                Enum.TryParse<Core.Configuration.UpdateCheckFrequency>(raw, out var frequency))
            {
                Services.UpdateCheckService.SetUpdateCheckFrequency(frequency);
            }
        }
    }
}
