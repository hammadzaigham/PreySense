using System.Windows;
using System.Windows.Controls.Primitives;

namespace PreySense.Frontend.Controls
{
    public class RectangularSwitch : ToggleButton
    {
        static RectangularSwitch()
        {
            DefaultStyleKeyProperty.OverrideMetadata(
                typeof(RectangularSwitch),
                new FrameworkPropertyMetadata(typeof(RectangularSwitch)));
        }

        public static readonly DependencyProperty OnTextProperty =
            DependencyProperty.Register(
                nameof(OnText),
                typeof(string),
                typeof(RectangularSwitch),
                new PropertyMetadata("│", OnLabelChanged));

        public string OnText
        {
            get => (string)GetValue(OnTextProperty);
            set => SetValue(OnTextProperty, value);
        }

        public static readonly DependencyProperty OffTextProperty =
            DependencyProperty.Register(
                nameof(OffText),
                typeof(string),
                typeof(RectangularSwitch),
                new PropertyMetadata("○", OnLabelChanged));

        public string OffText
        {
            get => (string)GetValue(OffTextProperty);
            set => SetValue(OffTextProperty, value);
        }

        private static readonly DependencyPropertyKey HasOptionLabelsPropertyKey = DependencyProperty.RegisterReadOnly(
            nameof(HasOptionLabels), typeof(bool), typeof(RectangularSwitch), new PropertyMetadata(false));

        public static readonly DependencyProperty HasOptionLabelsProperty = HasOptionLabelsPropertyKey.DependencyProperty;
        public bool HasOptionLabels => (bool)GetValue(HasOptionLabelsProperty);

        private static void OnLabelChanged(DependencyObject sender, DependencyPropertyChangedEventArgs e)
        {
            var toggle = (RectangularSwitch)sender;
            toggle.SetValue(HasOptionLabelsPropertyKey,
                (!string.IsNullOrWhiteSpace(toggle.OnText) && toggle.OnText is not ("│" or "|" or "I")) ||
                (!string.IsNullOrWhiteSpace(toggle.OffText) && toggle.OffText is not ("○" or "O")));
        }
    }
}
