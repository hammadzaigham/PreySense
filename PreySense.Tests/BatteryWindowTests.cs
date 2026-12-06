using System;
using System.Collections.Generic;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Media;
using PreySense.Battery;
using PreySense.Frontend.Views;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
[TestCategory("UI")]
public class BatteryWindowTests
{
    private static void RunWithResources(Action action) => WpfTestApplication.Invoke(() =>
    {
        var app = Application.Current!;
        string assemblyName = typeof(PreySense.Frontend.App).Assembly.GetName().Name!;
        var added = new List<ResourceDictionary>();
        foreach (string path in new[]
        {
            "Styles/Colors.xaml",
            "Styles/Typography.xaml",
            "Styles/Spacing.xaml",
            "Styles/LucideIcons.xaml",
            "Styles/Controls.xaml"
        })
        {
            var dict = (ResourceDictionary)Application.LoadComponent(
                new Uri($"/{assemblyName};component/{path}", UriKind.Relative));
            app.Resources.MergedDictionaries.Add(dict);
            added.Add(dict);
        }

        try
        {
            action();
        }
        finally
        {
            foreach (var dict in added)
                app.Resources.MergedDictionaries.Remove(dict);
        }
    });

    [TestMethod]
    public void RenderBeforeShow_PopulatesSectionsAndAvoidsEditableChargeLimitControls() => RunWithResources(() =>
    {
        var window = new BatteryWindow();
        try
        {
            var reading = new BatteryPowerReading(
                PowerWatts: 42.5,
                RateMilliwatts: 42500,
                IsAcConnected: true,
                IsRelativeUnits: false,
                IsUnsupported: false,
                HasBattery: true,
                State: BatteryPowerState.Charging,
                BatteryPercent: 74f,
                RemainingMwh: 55_000,
                VoltageMv: 15_400,
                RuntimeSeconds: null);

            window.Render(reading, (31.5, 15_400, 2_760, [3_850, 3_852, 3_848, 3_851]));

            Assert.AreEqual(Visibility.Collapsed, window.HealthSection.Visibility);
            Assert.AreEqual(Visibility.Visible, window.LiveSection.Visibility);
            Assert.AreEqual(Visibility.Visible, window.ElectricalRows.Visibility);
            Assert.AreEqual(Visibility.Visible, window.InfoSection.Visibility);
            Assert.AreEqual(Visibility.Collapsed, window.Unavailable.Visibility);

            // Ensure content is already measured before Show() and no editable charge-limit controls exist.
            var content = (FrameworkElement)window.Content;
            content.Measure(new Size(window.Width, double.PositiveInfinity));
            Assert.IsGreaterThan(120d, content.DesiredSize.Height);
            Assert.IsGreaterThan(0, window.LiveRows.Items.Count);
            Assert.IsGreaterThan(0, window.ElectricalRows.Items.Count);
            Assert.IsGreaterThan(0, window.InfoRows.Items.Count);

            var interactiveInputs = new List<DependencyObject>();
            CollectVisuals(window, obj =>
            {
                if (obj is Slider or TextBox or CheckBox or ComboBox or ToggleButton)
                    interactiveInputs.Add(obj);
            });
            Assert.IsEmpty(interactiveInputs);
        }
        finally
        {
            window.Close();
        }
    });

    [TestMethod]
    public void RenderWithNoReadings_HidesSectionsAndShowsUnavailable() => RunWithResources(() =>
    {
        var window = new BatteryWindow();
        try
        {
            window.Render(null, (null, null, null, Array.Empty<int>()));

            Assert.AreEqual(Visibility.Collapsed, window.HealthSection.Visibility);
            Assert.AreEqual(Visibility.Collapsed, window.LiveSection.Visibility);
            Assert.AreEqual(Visibility.Collapsed, window.ElectricalRows.Visibility);
            Assert.AreEqual(Visibility.Collapsed, window.InfoSection.Visibility);
            Assert.AreEqual(Visibility.Visible, window.Unavailable.Visibility);
        }
        finally
        {
            window.Close();
        }
    });

    [TestMethod]
    [DataRow(BatteryHealthControlState.Optimized, false, false, Visibility.Visible, false, Visibility.Collapsed, "Never")]
    [DataRow(BatteryHealthControlState.Optimized, true, false, Visibility.Visible, true, Visibility.Collapsed, "Never")]
    [DataRow(BatteryHealthControlState.Full, true, true, Visibility.Visible, true, Visibility.Collapsed, "Dec 6, 2026")]
    [DataRow(BatteryHealthControlState.Calibration, true, false, Visibility.Collapsed, false, Visibility.Visible, "In progress")]
    [DataRow(BatteryHealthControlState.Unsupported, false, false, Visibility.Visible, false, Visibility.Collapsed, "Never")]
    public void RenderMaintenance_UpdatesCompactLastCalibratedCardByFirmwareState(
        BatteryHealthControlState state,
        bool writeQualified,
        bool hasLastCalibratedDate,
        Visibility expectedStartVisibility,
        bool expectedStartEnabled,
        Visibility expectedStopVisibility,
        string expectedValueText) => RunWithResources(() =>
    {
        var window = new BatteryWindow();
        try
        {
            var power = new BatteryPowerReading(
                PowerWatts: 0.0, RateMilliwatts: 0, IsAcConnected: true, BatteryPercent: 78f,
                State: BatteryPowerState.Idle, IsRelativeUnits: false,
                IsUnsupported: false, HasBattery: true,
                RemainingMwh: 60_000, VoltageMv: 15_400, RuntimeSeconds: null);
            var health = new BatteryHealthControlReading(
                state,
                (byte)state,
                0,
                IsWmiClassPresent: state != BatteryHealthControlState.Unsupported,
                state.ToString(),
                writeQualified ? (byte)3 : (byte)1);
            var cap = BatteryCalibrationService.EvaluateCapability(health, isCalibrationWriteQualified: writeQualified);
            DateTimeOffset? lastCalibrated = hasLastCalibratedDate
                ? new DateTimeOffset(2026, 12, 6, 18, 0, 0, TimeSpan.Zero)
                : null;

            window.RenderMaintenance(power, health, cap, previousState: null, lastCalibrated);

            Assert.AreEqual(Visibility.Visible, window.MaintenanceSection.Visibility);
            Assert.AreEqual(expectedStartVisibility, window.StartCalibrationButton.Visibility);
            Assert.AreEqual(expectedStartEnabled, window.StartCalibrationButton.IsEnabled);
            Assert.AreEqual(expectedStopVisibility, window.StopCalibrationButton.Visibility);
            Assert.AreEqual(expectedValueText, window.LastCalibratedValueText.Text);
        }
        finally
        {
            window.Close();
        }
    });

    [TestMethod]
    public async Task ReadFirmwareCalibrationState_RunsSafelyOffUiThread()
    {
        var (reading, cap) = await System.Threading.Tasks.Task.Run(
            () => BatteryWindow.ReadFirmwareCalibrationState(hardwareService: null));

        Assert.AreEqual(BatteryHealthControlState.Unsupported, reading.State);
        Assert.IsFalse(cap.HasBatteryControlWmiClass);
    }

    private static void CollectVisuals(DependencyObject root, Action<DependencyObject> visit)
    {
        visit(root);
        int count = VisualTreeHelper.GetChildrenCount(root);
        for (int i = 0; i < count; i++)
            CollectVisuals(VisualTreeHelper.GetChild(root, i), visit);
    }
}
