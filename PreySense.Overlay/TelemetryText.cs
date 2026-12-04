namespace PreySense.Overlay;

public static class TelemetryText
{
    public static string Format(double? value, string unit = "", int decimals = 0, bool allowZero = true)
    {
        if (!value.HasValue || !double.IsFinite(value.Value) || value < 0 || (!allowZero && value == 0)) return "—";
        return value.Value.ToString($"F{decimals}") + unit;
    }

    public static (string Value, string Unit) FormatParts(double? value, string unit = "", int decimals = 0, bool allowZero = true)
    {
        if (!value.HasValue || !double.IsFinite(value.Value) || value < 0 || (!allowZero && value == 0))
            return ("—", string.Empty);
        return (value.Value.ToString($"F{decimals}"), unit);
    }
}
