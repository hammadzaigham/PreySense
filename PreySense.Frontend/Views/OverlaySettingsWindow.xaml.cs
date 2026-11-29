using System;
using System.Collections.Generic;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using PreySense.Core.Configuration;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;
using PreySense.Overlay;

namespace PreySense.Frontend.Views;

public partial class OverlaySettingsWindow : Window
{
    private static readonly string[] HorizontalPositions = ["Left", "Center", "Right"];
    private static readonly string[] VerticalPositions = ["Top", "Center", "Bottom"];

    private bool _isInitializing = true;
    private readonly LatestBackgroundWorker<Dictionary<string, Action>> _settingsWorker;

    private Task QueueSetting(string key, Action save) =>
        _settingsWorker.Submit(new() { [key] = save });

    public OverlaySettingsWindow()
    {
        _settingsWorker = new(requests =>
        {
            foreach (var save in requests.Values) save();
            if (!Dispatcher.HasShutdownStarted)
                Dispatcher.BeginInvoke(new Action(HardwareOverlayManager.RefreshDisplayFlags));
        }, (pending, latest) => { foreach (var entry in latest) pending[entry.Key] = entry.Value; return pending; });

        InitializeComponent();
        MaxHeight = Math.Max(400, SystemParameters.WorkArea.Height - 40);
        MaxWidth = Math.Max(460, SystemParameters.WorkArea.Width - 40);
        UpdateScrollLimit();
        LoadSettings();
        _isInitializing = false;
        Loaded += (_, _) => UpdateScrollLimit();
        IsVisibleChanged += (_, _) =>
        {
            if (!IsVisible) return;
            _isInitializing = true;
            try { LoadSettings(); }
            finally { _isInitializing = false; }
        };
        Closed += async (_, _) => await _settingsWorker.StopAsync(drainPending: true);
    }

    private void UpdateScrollLimit()
    {
        if (OverlaySettingsTitleBar is null || OverlaySettingsScroll is null) return;
        var available = new Size(double.IsNaN(Width) ? MaxWidth : Width, double.PositiveInfinity);
        OverlaySettingsTitleBar.Measure(available);
        double titleBarHeight = Math.Max(32, OverlaySettingsTitleBar.DesiredSize.Height);
        OverlaySettingsScroll.MaxHeight = Math.Max(200, MaxHeight - titleBarHeight - 12);
        InvalidateMeasure();
    }

    private void LoadSettings()
    {
        var overlay = ConfigurationService.Instance.GetCurrent().Overlay;
        int scalePercent = Math.Clamp((int)Math.Round(overlay.ScalePercent / 5.0) * 5, 50, 200);
        int backgroundOpacityPercent = NormalizeSavedOpacity(overlay.BackgroundAlphaPercent);
        int textOpacityPercent = NormalizeSavedOpacity(overlay.TextAlphaPercent);

        DropdownOverlayTheme.SelectedIndex = (int)overlay.Theme;
        DropdownOrientation.SelectedIndex = (int)overlay.Orientation;
        CheckShowFps.IsChecked = overlay.ShowFps;
        SwitchShowCpuMetrics.IsChecked = overlay.ShowCpuMetrics;
        SwitchShowGpuMetrics.IsChecked = overlay.ShowGpuMetrics;
        SwitchShowHeaders.IsChecked = overlay.ShowHeaders;
        SwitchShowLabels.IsChecked = overlay.ShowLabels;
        SwitchShowLabels.Visibility = overlay.Orientation == OverlayOrientation.Vertical
            ? Visibility.Visible : Visibility.Collapsed;
        int entryGap = Math.Clamp(overlay.EntryGapPixels, 0, 24);
        SliderEntryGap.Value = entryGap;
        SliderEntryGap.ValueText = $"{entryGap} px";
        SliderHudScale.Value = scalePercent;
        SliderOpacity.Value = backgroundOpacityPercent;
        SliderTextOpacity.Value = textOpacityPercent;
        LabelHudScale.Text = $"{scalePercent}%";
        LabelOpacity.Text = $"{backgroundOpacityPercent}%";
        LabelTextOpacity.Text = $"{textOpacityPercent}%";
        DropdownHorizontalPos.ItemsSource = HorizontalPositions;
        DropdownVerticalPos.ItemsSource = VerticalPositions;
        DropdownHorizontalPos.SelectedItem = string.IsNullOrWhiteSpace(overlay.PositionHorizontal) ? "Left" : overlay.PositionHorizontal;
        DropdownVerticalPos.SelectedItem = string.IsNullOrWhiteSpace(overlay.PositionVertical) ? "Top" : overlay.PositionVertical;
    }

    private async void OverlayTheme_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_isInitializing || DropdownOverlayTheme.SelectedIndex < 0) return;
        var theme = (OverlayTheme)DropdownOverlayTheme.SelectedIndex;
        // Re-selecting the same theme must not wipe hand-edited colors/opacity.
        if (theme == ConfigurationService.Instance.GetCurrent().Overlay.Theme) return;
        _isInitializing = true;
        IsEnabled = false;
        try
        {
            await _settingsWorker.WhenIdleAsync();
            await Task.Run(() => ConfigurationService.Instance.Update(config => config.Overlay.ApplyTheme(theme)));
            LoadSettings();
            HardwareOverlayManager.RefreshDisplayFlags();
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not apply overlay theme: {ex}");
            LoadSettings();
            if (IsLoaded)
                new CustomModalDialog
                {
                    Owner = this,
                    HeaderSubtitle = LocalizationService.Translate("Overlay Settings"),
                    Message = ex.Message,
                    ConfirmText = LocalizationService.Translate("OK"),
                    ShowCancelButton = false
                }.ShowDialog();
        }
        finally { _isInitializing = false; IsEnabled = true; }
    }

    // Older preferences store opacity as an alpha byte; current preferences use percent.
    private static int NormalizeSavedOpacity(int savedOpacity)
    {
        double percent = savedOpacity > 100 ? savedOpacity / 255.0 * 100 : savedOpacity;
        return Math.Clamp((int)Math.Round(percent / 10) * 10, 0, 100);
    }

    private void PositionDropdown_SelectionChanged(object? sender, SelectionChangedEventArgs? e)
    {
        if (_isInitializing) return;
        if (DropdownHorizontalPos.SelectedItem is not string horizontalPosition ||
            DropdownVerticalPos.SelectedItem is not string verticalPosition) return;

        _ = QueueSetting("position", () =>
        {
            ConfigurationService.Instance.Update(config =>
            {
                config.Overlay.PositionHorizontal = horizontalPosition;
                config.Overlay.PositionVertical = verticalPosition;
            });
            if (!Dispatcher.HasShutdownStarted)
                Dispatcher.BeginInvoke(new Action(() => HardwareOverlayManager.Reposition(horizontalPosition, verticalPosition, persist: false)));
        });
    }

    private void Orientation_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_isInitializing || DropdownOrientation.SelectedIndex < 0) return;
        var orientation = (OverlayOrientation)DropdownOrientation.SelectedIndex;
        SwitchShowLabels.Visibility = orientation == OverlayOrientation.Vertical
            ? Visibility.Visible : Visibility.Collapsed;
        _isInitializing = true;
        try { SwitchShowHeaders.IsChecked = orientation == OverlayOrientation.Horizontal; }
        finally { _isInitializing = false; }
        QueueOrientationAndHeaders();
    }

    private void OverlayContent_Changed(object sender, RoutedEventArgs e)
    {
        if (_isInitializing) return;
        bool showFps = CheckShowFps.IsChecked == true;
        bool showCpu = SwitchShowCpuMetrics.IsChecked == true;
        bool showGpu = SwitchShowGpuMetrics.IsChecked == true;
        if (!showFps && !showCpu && !showGpu)
        {
            _isInitializing = true;
            try
            {
                if (sender is SettingSwitchRow device)
                    device.IsChecked = true;
                else
                    CheckShowFps.IsChecked = true;
            }
            finally { _isInitializing = false; }
            return;
        }

        _ = QueueSetting("content", () => ConfigurationService.Instance.Update(config =>
        {
            config.Overlay.ShowFps = showFps;
            config.Overlay.ShowCpuMetrics = showCpu;
            config.Overlay.ShowGpuMetrics = showGpu;
        }));
    }

    private void ShowLabels_Changed(object sender, RoutedEventArgs e)
    {
        if (_isInitializing) return;
        bool showLabels = SwitchShowLabels.IsChecked == true;
        _ = QueueSetting("showLabels", () => ConfigurationService.Instance.Update(config =>
            config.Overlay.ShowLabels = showLabels));
    }

    private void ShowHeaders_Changed(object sender, RoutedEventArgs e)
    {
        if (!_isInitializing)
            QueueOrientationAndHeaders();
    }

    private void QueueOrientationAndHeaders()
    {
        if (DropdownOrientation.SelectedIndex < 0) return;
        var orientation = (OverlayOrientation)DropdownOrientation.SelectedIndex;
        bool showHeaders = SwitchShowHeaders.IsChecked == true;
        _ = QueueSetting("orientationAndHeaders", () => ConfigurationService.Instance.Update(config =>
        {
            config.Overlay.Orientation = orientation;
            config.Overlay.ShowHeaders = showHeaders;
        }));
    }

    private void SliderEntryGap_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (SliderEntryGap is null) return;
        int value = Math.Clamp((int)Math.Round(e.NewValue), 0, 24);
        SliderEntryGap.ValueText = $"{value} px";
    }

    private void SliderEntryGap_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (SliderEntryGap is null) return;
        int value = Math.Clamp((int)Math.Round(SliderEntryGap.Value), 0, 24);
        if (Math.Abs(SliderEntryGap.Value - value) > 0.01)
        {
            SliderEntryGap.Value = value;
            return;
        }
        SliderEntryGap.ValueText = $"{value} px";
        if (_isInitializing) return;
        _ = QueueSetting("entryGap", () =>
        {
            ConfigurationService.Instance.Update(config => config.Overlay.EntryGapPixels = value);
            if (!Dispatcher.HasShutdownStarted)
                Dispatcher.BeginInvoke(new Action(HardwareOverlayManager.RefreshDisplayFlags));
        });
    }

    private void SliderHudScale_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (LabelHudScale is null) return;
        int value = Math.Clamp((int)Math.Round(e.NewValue / 5.0) * 5, 50, 200);
        LabelHudScale.Text = $"{value}%";
    }

    private void SliderHudScale_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (LabelHudScale is null) return;
        int value = Math.Clamp((int)Math.Round(SliderHudScale.Value / 5.0) * 5, 50, 200);
        if (Math.Abs(SliderHudScale.Value - value) > 0.01)
        {
            SliderHudScale.Value = value;
            return;
        }
        LabelHudScale.Text = $"{value}%";
        if (!_isInitializing)
            _ = QueueSetting("scale", () => AppConfig.Set("overlay_scale_percent", value));
    }

    private void SliderOpacity_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (LabelOpacity is null) return;
        int value = Math.Clamp((int)Math.Round(e.NewValue / 10.0) * 10, 0, 100);
        LabelOpacity.Text = $"{value}%";
    }

    private void SliderOpacity_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (LabelOpacity is null) return;
        int value = Math.Clamp((int)Math.Round(SliderOpacity.Value / 10.0) * 10, 0, 100);
        if (Math.Abs(SliderOpacity.Value - value) > 0.01)
        {
            SliderOpacity.Value = value;
            return;
        }
        LabelOpacity.Text = $"{value}%";
        if (!_isInitializing)
            _ = QueueSetting("opacity", () => AppConfig.Set("overlay_alpha", value));
    }

    private void SliderTextOpacity_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (LabelTextOpacity is null) return;
        int value = Math.Clamp((int)Math.Round(e.NewValue / 10.0) * 10, 0, 100);
        LabelTextOpacity.Text = $"{value}%";
    }

    private void SliderTextOpacity_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (LabelTextOpacity is null) return;
        int value = Math.Clamp((int)Math.Round(SliderTextOpacity.Value / 10.0) * 10, 0, 100);
        if (Math.Abs(SliderTextOpacity.Value - value) > 0.01)
        {
            SliderTextOpacity.Value = value;
            return;
        }
        LabelTextOpacity.Text = $"{value}%";
        if (!_isInitializing)
            _ = QueueSetting("textOpacity", () => AppConfig.Set("overlay_text_alpha", value));
    }
}
