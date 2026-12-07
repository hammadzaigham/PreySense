using PreySense.Core.Services;

namespace PreySense.Tests;

[TestClass]
public class TemperatureDisplayTests
{
    [DataTestMethod]
    [DataRow("0", false)]
    [DataRow("1", true)]
    [DataRow("2", false)]
    [DataRow(null, false)]
    public void WindowsMeasurementPreferenceMapsToDisplayUnit(string? preference, bool fahrenheit)
    {
        Assert.AreEqual(fahrenheit, TemperatureDisplay.FromMeasurementSystem(preference).UseFahrenheit);
    }

    [DataTestMethod]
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
}
