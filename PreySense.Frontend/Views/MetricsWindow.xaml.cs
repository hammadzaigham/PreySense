using System;
using System.Collections.Generic;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
using System.Windows.Threading;
using PreySense.Core.Configuration;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;
using PreySense.Overlay;

namespace PreySense.Frontend.Views;

public partial class MetricsWindow : Window
{
    private bool _isInitializing = true;
    private List<OverlaySlotConfig>? _slots;
    private readonly LatestBackgroundWorker<Dictionary<string, Action>> _settingsWorker;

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
        MaxHeight = Math.Max(400, SystemParameters.WorkArea.Height - 40);
        MaxWidth = Math.Max(420, SystemParameters.WorkArea.Width - 40);
        UpdateScrollLimit();
        LoadSettings();
        BuildColumnSlots();
        _isInitializing = false;
        Loaded += (_, _) => UpdateScrollLimit();
        IsVisibleChanged += (_, _) =>
        {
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
        Closed += async (_, _) =>
        {
            OverlayBridge.EnabledChanged -= OnOverlayEnabledChanged;
            await _settingsWorker.StopAsync(drainPending: true);
        };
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
    }

    private List<OverlaySlotConfig> NormalizeCoupledSlots()
    {
        _slots = OverlayMetricCoupling.NormalizeToCoupled(_slots ?? AppConfig.LoadOverlaySlots());
        return _slots;
    }

    private void BuildColumnSlots()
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
                Text = LocalizationService.Format("Slot {0}", colIndex + 1),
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
                Height = 28.0,
                Margin = new Thickness(0, 0, 10, 0),
                FontSize = fontSize,
                HorizontalAlignment = HorizontalAlignment.Stretch,
                VerticalAlignment = VerticalAlignment.Center
            };
            var itemTemplate = new DataTemplate(typeof(OverlayMetricCoupling.Couple));
            var factory = new FrameworkElementFactory(typeof(TextBlock));
            factory.SetBinding(TextBlock.TextProperty, new Binding(nameof(OverlayMetricCoupling.Couple.Id)));
            itemTemplate.VisualTree = factory;
            metricCombo.ItemTemplate = itemTemplate;
            Grid.SetColumn(metricCombo, 1);

            string graphLabel = LocalizationService.Translate("Show graph");
            var graphSwitch = new RectangularSwitch
            {
                Width = 56,
                Height = 28,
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
                System.Windows.Automation.AutomationProperties.SetName(removeCol, LocalizationService.Translate("Remove Slot"));
                removeCol.Click += (_, _) => RemoveColumn(colIndex);
                Grid.SetColumn(removeCol, 3);
                cellGrid.Children.Add(removeCol);
            }

            Border cellBorder = new Border
            {
                Padding = new Thickness(8, 3, 8, 3),
                Margin = new Thickness(0, 0, 0, 2),
                CornerRadius = new CornerRadius(4),
                BorderThickness = new Thickness(1),
                HorizontalAlignment = HorizontalAlignment.Stretch,
                Child = cellGrid
            };
            cellBorder.SetResourceReference(Border.BackgroundProperty, "SurfaceOverlayLightBrush");
            cellBorder.SetResourceReference(Border.BorderBrushProperty, "BorderSubtleBrush");
            PanelColumnsContainer.Children.Add(cellBorder);
        }

        UpdateScrollLimit();
    }

    private void UpdateScrollLimit()
    {
        if (MetricsTitleBar is null || MetricsScroll is null) return;
        var available = new Size(double.IsNaN(Width) ? MaxWidth : Width, double.PositiveInfinity);
        MetricsTitleBar.Measure(available);
        double titleBarHeight = Math.Max(32, MetricsTitleBar.DesiredSize.Height);
        MetricsScroll.MaxHeight = Math.Max(200, MaxHeight - titleBarHeight - 12);
        InvalidateMeasure();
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
        BuildColumnSlots();
    }

    private void OverlayToggle_Changed(object sender, RoutedEventArgs e)
    {
        if (_isInitializing) return;
        int value = CheckEnableOverlay.IsChecked == true ? 1 : 0;
        _ = QueueSetting("enabled", () => AppConfig.Set("overlay", value));
    }

    private void BtnOpenOverlaySettings_Click(object sender, RoutedEventArgs e)
    {
        var settingsWindow = new OverlaySettingsWindow { Owner = this };
        settingsWindow.ShowDialog();
    }
}
