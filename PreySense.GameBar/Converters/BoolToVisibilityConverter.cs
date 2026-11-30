using System;
using Windows.UI.Xaml;
using Windows.UI.Xaml.Data;

namespace PreySense.GameBar.Converters
{
    public sealed class BoolToVisibilityConverter : IValueConverter
    {
        public bool Invert { get; set; }

        public object Convert(object value, Type targetType, object parameter, string language)
        {
            bool flag = value is bool && (bool)value;
            if (Invert)
            {
                flag = !flag;
            }

            return flag ? Visibility.Visible : Visibility.Collapsed;
        }

        public object ConvertBack(object value, Type targetType, object parameter, string language)
        {
            bool isVisible = value is Visibility && ((Visibility)value) == Visibility.Visible;
            return Invert ? !isVisible : isVisible;
        }
    }
}
