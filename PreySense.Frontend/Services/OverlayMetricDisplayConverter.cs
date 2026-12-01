using System.Globalization;
using System.Windows.Data;

namespace PreySense.Frontend.Services;

/// <summary>
/// Maps overlay metric couple Ids (telemetry keys) to localized descriptive labels.
/// Short on-screen abbreviations (Usg/Tmp/…) stay in the Overlay renderer.
/// </summary>
public sealed class OverlayMetricDisplayConverter : IValueConverter
{
    public object? Convert(object? value, Type targetType, object? parameter, CultureInfo culture)
    {
        if (value is not string id || string.IsNullOrEmpty(id))
            return value;
        string key = id switch
        {
            "Power Limit" => "Power_Limit",
            "Memory Speed" => "Memory_Speed",
            "Fan Speed" => "Fan_Speed",
            "Battery Temp" => "Battery_Temp",
            "Hybrid Throttle" => "Hybrid_Throttle",
            _ => id
        };
        return LocalizationService.Get(key);
    }

    public object? ConvertBack(object? value, Type targetType, object? parameter, CultureInfo culture)
        => value;
}
