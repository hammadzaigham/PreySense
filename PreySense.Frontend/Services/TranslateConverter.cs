using System.Globalization;
using System.Windows.Controls;
using System.Windows.Data;

namespace PreySense.Frontend.Services;

/// <summary>
/// Converts a resource key (or ComboBoxItem whose content is a key) to the localized string.
/// </summary>
public sealed class TranslateConverter : IValueConverter
{
    public object? Convert(object? value, Type targetType, object? parameter, CultureInfo culture)
    {
        if (value is string key)
        {
            string localized = LocalizationService.Get(key);
            return localized == key && parameter is string fallback ? fallback : localized;
        }
        if (value is ComboBoxItem item && item.Content is string content)
            return LocalizationService.Get(content);
        return value;
    }

    public object? ConvertBack(object? value, Type targetType, object? parameter, CultureInfo culture)
        => value;
}
