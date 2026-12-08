using System.Globalization;
using System.Runtime.InteropServices;
using System.Text;

namespace PreySense.Core.Services;

public enum TemperatureUnitPreference
{
    Celsius = 0,
    Fahrenheit = 1
}

/// <summary>Presentation only. Sensors, persisted profiles and thermal control remain Celsius.</summary>
public readonly record struct TemperatureDisplay(bool UseFahrenheit)
{
    // Snapshot once per process or updated when the user toggles TemperatureUnitPreference.
    public static TemperatureDisplay Current { get; private set; } = new(false);

    public static event EventHandler? PreferenceChanged;

    public static void SetPreference(TemperatureUnitPreference preference)
    {
        var next = new TemperatureDisplay(preference == TemperatureUnitPreference.Fahrenheit);
        if (Current == next)
            return;
        Current = next;
        PreferenceChanged?.Invoke(null, EventArgs.Empty);
    }

    public string Unit => UseFahrenheit ? "°F" : "°C";
    public double ToDisplay(double celsius) => UseFahrenheit ? celsius * 9 / 5 + 32 : celsius;
    public double ToCelsius(double displayed) => UseFahrenheit ? (displayed - 32) * 5 / 9 : displayed;
    public int ToWholeCelsius(double displayed) => (int)Math.Round(ToCelsius(displayed), MidpointRounding.AwayFromZero);
    public string FormatNumber(double celsius, int decimals = 0) =>
        ToDisplay(celsius).ToString($"F{decimals}", CultureInfo.CurrentCulture);
    public string Format(double celsius, int decimals = 0) => FormatNumber(celsius, decimals) + Unit;

    public string FormatReading(double? celsius, bool allowZero = true) =>
        celsius is double value && double.IsFinite(value) && value >= 0 && (allowZero || value != 0)
            ? Format(value) : "—";

    // Differences are scaled without the Fahrenheit offset.
    public string FormatDifference(double celsius) =>
        (UseFahrenheit ? celsius * 9 / 5 : celsius).ToString("0.#", CultureInfo.CurrentCulture) + Unit;

    internal static TemperatureDisplay FromMeasurementSystem(string? value) => new(value == "1");

    private static TemperatureDisplay ReadWindowsPreference()
    {
        if (!OperatingSystem.IsWindows()) return new(false);
        const uint LocaleIMeasure = 0x0000000D;
        var buffer = new StringBuilder(2);
        // Null locale name = LOCALE_NAME_USER_DEFAULT. Do not suppress user overrides.
        return GetLocaleInfoEx(null, LocaleIMeasure, buffer, buffer.Capacity) > 0
            ? FromMeasurementSystem(buffer.ToString()) : new(false);
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern int GetLocaleInfoEx(string? localeName, uint lcType, StringBuilder data, int dataLength);
}
