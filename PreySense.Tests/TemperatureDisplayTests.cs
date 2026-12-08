using PreySense.Core.Services;

namespace PreySense.Tests;

[TestClass]
public class TemperatureDisplayTests
{
    [TestMethod]
    [DataRow("0", false)]
    [DataRow("1", true)]
    [DataRow("2", false)]
    [DataRow(null, false)]
    public void WindowsMeasurementPreferenceMapsToDisplayUnit(string? preference, bool fahrenheit)
    {
        Assert.AreEqual(fahrenheit, TemperatureDisplay.FromMeasurementSystem(preference).UseFahrenheit);
    }

    [TestMethod]
    [DataRow(0, 32)]
    [DataRow(25, 77)]
    [DataRow(50, 122)]
    [DataRow(100, 212)]
    [DataRow(127, 261)]
    public void AbsoluteTemperatureAndIntegerEditorRoundTrip(int celsius, int fahrenheit)
    {
        var display = new TemperatureDisplay(true);
        Assert.AreEqual(fahrenheit, (int)Math.Round(display.ToDisplay(celsius)));
        Assert.AreEqual(celsius, display.ToWholeCelsius(fahrenheit));
        Assert.AreEqual($"{fahrenheit}°F", display.Format(celsius));
        Assert.AreEqual($"{celsius}°C", new TemperatureDisplay(false).Format(celsius));
    }

    [TestMethod]
    public void EveryNativeThresholdRoundTripsWithoutChangingCelsius()
    {
        var display = new TemperatureDisplay(true);
        for (int celsius = 0; celsius <= 127; celsius++)
            Assert.AreEqual(celsius, display.ToWholeCelsius(Math.Round(display.ToDisplay(celsius))));
    }

    [TestMethod]
    [DataRow(false, "CPU 65°C / GPU 48°C")]
    [DataRow(true, "CPU 149°F / GPU 118°F")]
    public void VerifiedDiagnosticsFormatRawCelsiusInSelectedUnit(bool fahrenheit, string expected)
    {
        var fans = new PreySense.Core.Diagnostics.FansThermalDiagnosticsSection
        {
            VerifiedCpuTemperatureC = 65,
            VerifiedGpuTemperatureC = 48
        };
        var display = new TemperatureDisplay(fahrenheit);
        Assert.AreEqual(expected, PreySense.Frontend.Views.DiagnosticsWindow.FormatVerifiedTemperatures(fans, display));
        Assert.AreEqual(string.Empty, PreySense.Frontend.Views.DiagnosticsWindow.FormatVerifiedTemperatures(new(), display));
    }

    [TestMethod]
    public void HysteresisDoesNotReceiveAbsoluteOffsetAndMissingReadingsRemainMissing()
    {
        var display = new TemperatureDisplay(true);
        Assert.AreEqual("9°F", display.FormatDifference(5));
        Assert.AreEqual("0°F", display.FormatDifference(0));
        Assert.AreEqual("—", display.FormatReading(null));
        Assert.AreEqual("—", display.FormatReading(-1));
        Assert.AreEqual("—", display.FormatReading(double.NaN));
        Assert.AreEqual("—", display.FormatReading(0, allowZero: false));
        Assert.AreEqual("32°F", display.FormatReading(0));
        Assert.AreEqual("122°F", display.FormatReading(50));
    }

    [TestMethod]
    [DoNotParallelize]
    public void SetPreference_RaisesPreferenceChangedOnlyWhenUnitChanges()
    {
        var previous = TemperatureDisplay.Current.UseFahrenheit
            ? TemperatureUnitPreference.Fahrenheit
            : TemperatureUnitPreference.Celsius;
        int events = 0;
        void Handler(object? sender, EventArgs args) => events++;
        TemperatureDisplay.PreferenceChanged += Handler;
        try
        {
            TemperatureDisplay.SetPreference(TemperatureUnitPreference.Celsius);
            events = 0;
            TemperatureDisplay.SetPreference(TemperatureUnitPreference.Celsius);
            Assert.AreEqual(0, events);

            TemperatureDisplay.SetPreference(TemperatureUnitPreference.Fahrenheit);
            Assert.IsTrue(TemperatureDisplay.Current.UseFahrenheit);
            Assert.AreEqual(1, events);

            TemperatureDisplay.SetPreference(TemperatureUnitPreference.Fahrenheit);
            Assert.AreEqual(1, events);
        }
        finally
        {
            TemperatureDisplay.PreferenceChanged -= Handler;
            TemperatureDisplay.SetPreference(previous);
        }
    }
}
