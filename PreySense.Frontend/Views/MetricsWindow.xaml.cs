using System;
using System.Collections.Generic;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
using System.Windows.Threading;
using PreySense.Battery;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Overlay;

namespace PreySense.Frontend.Views;

public partial class MetricsWindow : Window
{
    private static readonly string[] HorizontalPositions = ["Left", "Center", "Right"];
    private static readonly string[] VerticalPositions = ["Top", "Center", "Bottom"];

    private bool _isInitializing = true;
    private List<OverlaySlotConfig>? _slots;
    private readonly LatestBackgroundWorker<Dictionary<string, Action>> _settingsWorker;
    private volatile bool _batteryTelemetryVisible;
    private TelemetrySnapshot _latestBatterySnapshot;
    private int _batteryUiUpdateQueued;
    private bool _disposed;

    private Task QueueSetting(string key, Action save) =>
        _settingsWorker.Submit(new() { [key] = save });

    private void QueueSlots(List<OverlaySlotConfig> slots)
    {
        var snapshot = OverlayMetricCoupling.NormalizeToCoupled(slots);
        _ = QueueSetting("slots", () =>
        {
            ConfigurationService.Instance.Update(config =>
            {
                config.Overlay.Slots = snapshot;
                config.Overlay.Columns = snapshot.Count;
                config.Overlay.Rows = 2;
            });
        });
    }

    public MetricsWindow()
    {
        _settingsWorker = new(requests =>
        {
            foreach (var save in requests.Values) save();
            if (!Dispatcher.HasShutdownStarted)
                Dispatcher.BeginInvoke(new Action(HardwareOverlayManager.RefreshDisplayFlags));
        }, (pending, latest) => { foreach (var entry in latest) pending[entry.Key] = entry.Value; return pending; });

        InitializeComponent();
        MaxWidth = Math.Max(420, SystemParameters.WorkArea.Width - 40);
        LoadSettings();
        BuildColumnSlots();
        _isInitializing = false;
        IsVisibleChanged += (_, _) =>
        {
            SetBatteryTelemetryVisible(IsVisible);
            if (!IsVisible) return;
            _isInitializing = true;
            try
            {
                LoadSettings();
                BuildColumnSlots();
            }
            finally { _isInitializing = false; }
        };
        OverlayBridge.EnabledChanged += OnOverlayEnabledChanged;
        Closed += (_, _) =>
        {
            _disposed = true;
            SetBatteryTelemetryVisible(false);
            OverlayBridge.EnabledChanged -= OnOverlayEnabledChanged;
            _settingsWorker.StopAsync(drainPending: true).GetAwaiter().GetResult();
            try { ConfigurationService.Instance.Flush(); }
            catch (Exception ex) { AppLogger.Error($"Metrics overlay settings flush failed: {ex}"); }
        };
    }

    internal void SetBatteryTelemetryVisible(bool visible)
    {
        if (_disposed) visible = false;
        if (_batteryTelemetryVisible == visible) return;
        _batteryTelemetryVisible = visible;
        if (visible)
            TelemetryCoordinator.SnapshotAvailable += OnBatteryTelemetrySnapshot;
        else
            TelemetryCoordinator.SnapshotAvailable -= OnBatteryTelemetrySnapshot;
        TelemetryCoordinator.SetDemand(TelemetryDemand.MetricsWindow, visible);

        TextBatteryPower.Text = "—";
        TextBatteryState.Text = "—";
        TextBatterySummary.Text = "—";
        TextBatteryPower.SetResourceReference(TextBlock.ForegroundProperty, "TextMutedBrush");
        TextBatteryState.SetResourceReference(TextBlock.ForegroundProperty, "TextMutedBrush");
    }

    private void OnBatteryTelemetrySnapshot(TelemetrySnapshot snapshot)
    {
        if (!_batteryTelemetryVisible || _disposed || Dispatcher.HasShutdownStarted) return;
        _latestBatterySnapshot = snapshot;
        if (Interlocked.Exchange(ref _batteryUiUpdateQueued, 1) != 0) return;
        Dispatcher.BeginInvoke(() =>
        {
            Interlocked.Exchange(ref _batteryUiUpdateQueued, 0);
            if (_batteryTelemetryVisible && !_disposed)
                ApplyBatteryTelemetry(_latestBatterySnapshot);
        });
    }

    internal void ApplyBatteryTelemetry(TelemetrySnapshot snapshot)
    {
        if (!_batteryTelemetryVisible || _disposed) return;
        var battery = MainViewModel.FormatBatteryTelemetry(snapshot.IsValid ? snapshot.BatteryPower : null);
        TextBatteryPower.Text = battery.PowerText;
        TextBatteryState.Text = battery.StateText;
        TextBatterySummary.Text = battery.SummaryText;

        string powerBrushKey = battery.State switch
        {
            BatteryPowerState.Charging => "SuccessTextBrush",
            BatteryPowerState.DischargingOnAc => "WarningTextBrush",
            BatteryPowerState.Unavailable => "TextMutedBrush",
            _ => "TextPrimaryBrush"
        };
        string stateBrushKey = battery.State switch
        {
            BatteryPowerState.Charging => "SuccessTextBrush",
            BatteryPowerState.DischargingOnAc => "WarningTextBrush",
            BatteryPowerState.Unavailable => "TextMutedBrush",
            _ => "TextSecondaryBrush"
        };
        TextBatteryPower.SetResourceReference(TextBlock.ForegroundProperty, powerBrushKey);
        TextBatteryState.SetResourceReference(TextBlock.ForegroundProperty, stateBrushKey);
    }

    private void OnOverlayEnabledChanged(bool enabled)
    {
        if (Dispatcher.CheckAccess())
            Apply();
        else
            Dispatcher.BeginInvoke(new Action(Apply));

        void Apply()
        {
            if (CheckEnableOverlay.IsChecked != enabled)
            {
                _isInitializing = true;
                CheckEnableOverlay.IsChecked = enabled;
                _isInitializing = false;
            }
        }
    }

    private void LoadSettings()
    {
        var overlay = ConfigurationService.Instance.GetCurrent().Overlay;
        _slots = OverlayMetricCoupling.NormalizeToCoupled(overlay.Slots);
        CheckEnableOverlay.IsChecked = overlay.Enabled;

        int scalePercent = Math.Clamp((int)Math.Round(overlay.ScalePercent / 5.0) * 5, 50, 200);
        int backgroundOpacityPercent = NormalizeSavedOpacity(overlay.BackgroundAlphaPercent);
        int textOpacityPercent = NormalizeSavedOpacity(overlay.TextAlphaPercent);

        Controls.ThemeChoices.ConfigureOverlay(DropdownOverlayTheme);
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

    private void OverlayTabs_SelectionChanged(object sender, RoutedEventArgs e)
    {
        if (PanelMetricSlots is null || PanelAppearanceLayout is null) return;
        bool showSlots = OverlayTabs.SelectedIndex == 0;
        PanelMetricSlots.Visibility = showSlots ? Visibility.Visible : Visibility.Collapsed;
        PanelAppearanceLayout.Visibility = showSlots ? Visibility.Collapsed : Visibility.Visible;
    }

    private List<OverlaySlotConfig> NormalizeCoupledSlots()
    {
        _slots = OverlayMetricCoupling.NormalizeToCoupled(_slots ?? AppConfig.LoadOverlaySlots());
        return _slots;
    }

    private void BuildColumnSlots(int revealIndex = -1)
    {
        PanelColumnsContainer.Children.Clear();
        double fontSize = (TryFindResource("FontSizeBody") as double?) ?? 12.0;
        List<OverlaySlotConfig> slots = NormalizeCoupledSlots();
        ButtonAddColumn.IsEnabled = slots.Count < OverlayConfig.MaxMetricSlots;

        for (int c = 0; c < slots.Count; c++)
        {
            int colIndex = c;
            OverlaySlotConfig slot = slots[c];
            var couple = OverlayMetricCoupling.Resolve(slot);

            // Label | metric | graph switch | remove
            Grid cellGrid = new Grid { HorizontalAlignment = HorizontalAlignment.Stretch };
            cellGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            cellGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            cellGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            cellGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            var slotLabel = new TextBlock
            {
                Text = LocalizationService.Format("Slot_0_2", colIndex + 1),
                FontSize = fontSize,
                FontWeight = FontWeights.SemiBold,
                VerticalAlignment = VerticalAlignment.Center,
                MinWidth = 56,
                Margin = new Thickness(0, 0, 10, 0)
            };
            Grid.SetColumn(slotLabel, 0);

            ComboBox metricCombo = new ComboBox
            {
                ItemsSource = OverlayMetricCoupling.All,
                SelectedItem = OverlayMetricCoupling.All.FirstOrDefault(x => x.Id == couple.Id) ?? OverlayMetricCoupling.All[0],
                MinWidth = 180.0,
                Height = 30.0,
                Margin = new Thickness(0, 0, 10, 0),
                FontSize = fontSize,
                HorizontalAlignment = HorizontalAlignment.Stretch,
                VerticalAlignment = VerticalAlignment.Center
            };
            var itemTemplate = new DataTemplate(typeof(OverlayMetricCoupling.Couple));
            var factory = new FrameworkElementFactory(typeof(TextBlock));
            // Id remains the telemetry key; display uses RESX (abbreviations stay on the overlay itself).
            factory.SetBinding(TextBlock.TextProperty, new Binding(nameof(OverlayMetricCoupling.Couple.Id))
            {
                Converter = new OverlayMetricDisplayConverter()
            });
            itemTemplate.VisualTree = factory;
            metricCombo.ItemTemplate = itemTemplate;
            Grid.SetColumn(metricCombo, 1);

            string graphLabel = LocalizationService.Get("Show_graph");
            var graphSwitch = new RectangularSwitch
            {
                Width = 58,
                Height = 26,
                VerticalAlignment = VerticalAlignment.Center,
                IsChecked = slot.ShowGraph && OverlayMetricCoupling.SupportsGraph(couple),
                IsEnabled = OverlayMetricCoupling.SupportsGraph(couple),
                ToolTip = graphLabel
            };
            System.Windows.Automation.AutomationProperties.SetName(graphSwitch, graphLabel);
            graphSwitch.Click += (_, _) =>
            {
                slot.ShowGraph = graphSwitch.IsChecked == true;
                QueueSlots(slots);
            };
            Grid.SetColumn(graphSwitch, 2);
            cellGrid.Children.Add(graphSwitch);

            metricCombo.SelectionChanged += (_, _) =>
            {
                if (_isInitializing) return;
                if (metricCombo.SelectedItem is OverlayMetricCoupling.Couple selected)
                    OverlayMetricCoupling.Apply(slot, selected);
                else
                    OverlayMetricCoupling.Apply(slot, OverlayMetricCoupling.All[0]);
                graphSwitch.IsEnabled = metricCombo.SelectedItem is OverlayMetricCoupling.Couple choice
                    && OverlayMetricCoupling.SupportsGraph(choice);
                graphSwitch.IsChecked = graphSwitch.IsEnabled && slot.ShowGraph;
                QueueSlots(slots);
            };

            cellGrid.Children.Add(slotLabel);
            cellGrid.Children.Add(metricCombo);
            if (slots.Count > 1)
            {
                Button removeCol = new Button
                {
                    VerticalAlignment = VerticalAlignment.Center,
                    Margin = new Thickness(8, 0, 0, 0)
                };
                removeCol.SetResourceReference(StyleProperty, "SettingIconButtonStyle");
                removeCol.SetResourceReference(ContentControl.ContentProperty, "Lucide.Minus");
                System.Windows.Automation.AutomationProperties.SetName(removeCol, LocalizationService.Get("Remove_Slot"));
                removeCol.Click += (_, _) => RemoveColumn(colIndex);
                Grid.SetColumn(removeCol, 3);
                cellGrid.Children.Add(removeCol);
            }

            Border cellBorder = new Border
            {
                Padding = new Thickness(0, 5, 0, 5),
                Margin = new Thickness(0),
                BorderThickness = new Thickness(0, 0, 0, c < slots.Count - 1 ? 1 : 0),
                Background = System.Windows.Media.Brushes.Transparent,
                HorizontalAlignment = HorizontalAlignment.Stretch,
                Child = cellGrid
            };
            cellBorder.SetResourceReference(Border.BorderBrushProperty, "SeparatorBrush");
            if (c == revealIndex)
                cellBorder.Loaded += OnAddedColumnLoaded;
            PanelColumnsContainer.Children.Add(cellBorder);
        }

    }

    private void RemoveColumn(int colIndex)
    {
        List<OverlaySlotConfig> slots = NormalizeCoupledSlots();
        if (slots.Count <= 1) return;
        slots.RemoveAt(colIndex);
        for (int i = 0; i < slots.Count; i++)
            slots[i].Column = i;
        _slots = slots;
        QueueSlots(slots);
        BuildColumnSlots();
    }

    private void ButtonAddColumn_Click(object sender, RoutedEventArgs e)
    {
        List<OverlaySlotConfig> slots = NormalizeCoupledSlots();
        if (slots.Count >= OverlayConfig.MaxMetricSlots) return;
        slots.Add(new OverlaySlotConfig
        {
            Row = 0,
            Column = slots.Count,
            CpuMetric = "None",
            GpuMetric = "None"
        });
        _slots = slots;
        QueueSlots(slots);
        BuildColumnSlots(slots.Count - 1);
    }

    private static void OnAddedColumnLoaded(object sender, RoutedEventArgs e)
    {
        var column = (FrameworkElement)sender;
        column.Loaded -= OnAddedColumnLoaded;
        Motion.PlayReveal(column);
    }

    private void OverlayToggle_Changed(object sender, RoutedEventArgs e)
    {
        if (_isInitializing) return;
        int value = CheckEnableOverlay.IsChecked == true ? 1 : 0;
        _ = QueueSetting("enabled", () => AppConfig.Set("overlay", value));
    }

    private async void OverlayTheme_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_isInitializing || DropdownOverlayTheme.SelectedIndex < 0) return;
        var theme = (OverlayTheme)DropdownOverlayTheme.SelectedIndex;
        if (theme == ConfigurationService.Instance.GetCurrent().Overlay.Theme) return;
        _isInitializing = true;
        IsEnabled = false;
        try
        {
            await _settingsWorker.WhenIdleAsync();
            await Task.Run(() => ConfigurationService.Instance.Update(config => config.Overlay.ApplyTheme(theme)));
            LoadSettings();
            HardwareOverlayManager.RefreshAppearance();
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not apply overlay theme: {ex}");
            LoadSettings();
            if (IsLoaded)
                new CustomModalDialog
                {
                    Owner = this,
                    HeaderSubtitle = LocalizationService.Get("Overlay_Settings"),
                    Message = ex.Message,
                    ConfirmText = LocalizationService.Get("OK"),
                    ShowCancelButton = false
                }.ShowDialog();
        }
        finally { _isInitializing = false; IsEnabled = true; }
    }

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
