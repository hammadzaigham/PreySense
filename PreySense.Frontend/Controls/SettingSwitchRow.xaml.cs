using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;

namespace PreySense.Frontend.Controls
{
    public partial class SettingSwitchRow : UserControl
    {
        public static readonly DependencyProperty InputAutomationIdProperty = DependencyProperty.Register(
            nameof(InputAutomationId), typeof(string), typeof(SettingSwitchRow), new PropertyMetadata(string.Empty));

        public string InputAutomationId
        {
            get => (string)GetValue(InputAutomationIdProperty);
            set => SetValue(InputAutomationIdProperty, value);
        }

        public SettingSwitchRow()
        {
            InitializeComponent();
        }

        public static readonly DependencyProperty IconProperty =
            DependencyProperty.Register(
                nameof(Icon),
                typeof(Geometry),
                typeof(SettingSwitchRow),
                new PropertyMetadata(null));

        public Geometry? Icon
        {
            get => (Geometry?)GetValue(IconProperty);
            set => SetValue(IconProperty, value);
        }

        public static readonly DependencyProperty TitleProperty =
            DependencyProperty.Register(
                nameof(Title),
                typeof(string),
                typeof(SettingSwitchRow),
                new PropertyMetadata(string.Empty));

        public string Title
        {
            get => (string)GetValue(TitleProperty);
            set => SetValue(TitleProperty, value);
        }

        public static readonly DependencyProperty IsCheckedProperty =
            DependencyProperty.Register(
                nameof(IsChecked),
                typeof(bool?),
                typeof(SettingSwitchRow),
                new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.BindsTwoWayByDefault, OnIsCheckedChanged));

        private static void OnIsCheckedChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
        {
            var row = (SettingSwitchRow)d;
            if (row.InnerSwitch != null && row.InnerSwitch.IsChecked != (bool?)e.NewValue)
                row.InnerSwitch.SetCurrentValue(System.Windows.Controls.Primitives.ToggleButton.IsCheckedProperty, e.NewValue);
        }

        public bool? IsChecked
        {
            get => (bool?)GetValue(IsCheckedProperty);
            set => SetValue(IsCheckedProperty, value);
        }

        public static readonly DependencyProperty OnTextProperty =
            DependencyProperty.Register(
                nameof(OnText),
                typeof(string),
                typeof(SettingSwitchRow),
                new PropertyMetadata("│"));

        public string OnText
        {
            get => (string)GetValue(OnTextProperty);
            set => SetValue(OnTextProperty, value);
        }

        public static readonly DependencyProperty OffTextProperty =
            DependencyProperty.Register(
                nameof(OffText),
                typeof(string),
                typeof(SettingSwitchRow),
                new PropertyMetadata("○"));

        public string OffText
        {
            get => (string)GetValue(OffTextProperty);
            set => SetValue(OffTextProperty, value);
        }

        public static readonly DependencyProperty WarningVisibilityProperty =
            DependencyProperty.Register(
                nameof(WarningVisibility),
                typeof(Visibility),
                typeof(SettingSwitchRow),
                new PropertyMetadata(Visibility.Collapsed));

        public Visibility WarningVisibility
        {
            get => (Visibility)GetValue(WarningVisibilityProperty);
            set => SetValue(WarningVisibilityProperty, value);
        }

        public static readonly DependencyProperty WarningToolTipProperty =
            DependencyProperty.Register(
                nameof(WarningToolTip),
                typeof(string),
                typeof(SettingSwitchRow),
                new PropertyMetadata(null));

        public string? WarningToolTip
        {
            get => (string?)GetValue(WarningToolTipProperty);
            set => SetValue(WarningToolTipProperty, value);
        }

        internal FrameworkElement WarningIconElement => WarningIcon;

        public static readonly DependencyProperty CommandProperty =
            DependencyProperty.Register(
                nameof(Command),
                typeof(ICommand),
                typeof(SettingSwitchRow),
                new PropertyMetadata(null));

        public ICommand? Command
        {
            get => (ICommand?)GetValue(CommandProperty);
            set => SetValue(CommandProperty, value);
        }

        public static readonly DependencyProperty CommandParameterProperty =
            DependencyProperty.Register(
                nameof(CommandParameter),
                typeof(object),
                typeof(SettingSwitchRow),
                new PropertyMetadata(null));

        public object? CommandParameter
        {
            get => GetValue(CommandParameterProperty);
            set => SetValue(CommandParameterProperty, value);
        }

        public static readonly DependencyProperty SwitchWidthProperty =
            DependencyProperty.Register(
                nameof(SwitchWidth),
                typeof(double),
                typeof(SettingSwitchRow),
                new PropertyMetadata(44.0));

        public double SwitchWidth
        {
            get => (double)GetValue(SwitchWidthProperty);
            set => SetValue(SwitchWidthProperty, value);
        }

        private void InnerSwitch_Changed(object sender, RoutedEventArgs e)
        {
            if (InnerSwitch.IsChecked != IsChecked)
                SetCurrentValue(IsCheckedProperty, InnerSwitch.IsChecked);
        }
    }
}
