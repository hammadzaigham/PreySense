using System.Collections;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Markup;

namespace PreySense.Frontend.Controls
{
    [ContentProperty(nameof(Items))]
    public partial class SettingDropdownRow : UserControl
    {
        public static readonly DependencyProperty InputAutomationIdProperty = DependencyProperty.Register(
            nameof(InputAutomationId), typeof(string), typeof(SettingDropdownRow), new PropertyMetadata(string.Empty));

        public string InputAutomationId
        {
            get => (string)GetValue(InputAutomationIdProperty);
            set => SetValue(InputAutomationIdProperty, value);
        }

        public static readonly DependencyProperty StateTextProperty = DependencyProperty.Register(
            nameof(StateText), typeof(string), typeof(SettingDropdownRow), new PropertyMetadata(string.Empty));

        public string StateText
        {
            get => (string)GetValue(StateTextProperty);
            set => SetValue(StateTextProperty, value);
        }

        public static readonly DependencyProperty IsOverriddenProperty = DependencyProperty.Register(
            nameof(IsOverridden), typeof(bool), typeof(SettingDropdownRow), new PropertyMetadata(false));

        public bool IsOverridden
        {
            get => (bool)GetValue(IsOverriddenProperty);
            set => SetValue(IsOverriddenProperty, value);
        }

        public static readonly DependencyProperty CanResetProperty = DependencyProperty.Register(
            nameof(CanReset), typeof(bool), typeof(SettingDropdownRow), new PropertyMetadata(false));

        public bool CanReset
        {
            get => (bool)GetValue(CanResetProperty);
            set => SetValue(CanResetProperty, value);
        }

        public static readonly DependencyProperty ResetToolTipProperty = DependencyProperty.Register(
            nameof(ResetToolTip), typeof(string), typeof(SettingDropdownRow), new PropertyMetadata(string.Empty));

        public string ResetToolTip
        {
            get => (string)GetValue(ResetToolTipProperty);
            set => SetValue(ResetToolTipProperty, value);
        }

        public static readonly DependencyProperty ResetAutomationIdProperty = DependencyProperty.Register(
            nameof(ResetAutomationId), typeof(string), typeof(SettingDropdownRow), new PropertyMetadata(string.Empty));

        public string ResetAutomationId
        {
            get => (string)GetValue(ResetAutomationIdProperty);
            set => SetValue(ResetAutomationIdProperty, value);
        }

        public event EventHandler? ResetRequested;

        private void Reset_Click(object sender, RoutedEventArgs e) =>
            ResetRequested?.Invoke(this, EventArgs.Empty);

        public SettingDropdownRow()
        {
            InitializeComponent();
        }

        public ItemCollection Items => InnerComboBox.Items;
        public ComboBox ComboBox => InnerComboBox;

        public static readonly DependencyProperty TitleProperty =
            DependencyProperty.Register(
                nameof(Title),
                typeof(string),
                typeof(SettingDropdownRow),
                new PropertyMetadata(string.Empty));

        public string Title
        {
            get => (string)GetValue(TitleProperty);
            set => SetValue(TitleProperty, value);
        }

        public static readonly DependencyProperty ItemsSourceProperty =
            DependencyProperty.Register(
                nameof(ItemsSource),
                typeof(IEnumerable),
                typeof(SettingDropdownRow),
                new PropertyMetadata(null));

        public IEnumerable ItemsSource
        {
            get => (IEnumerable)GetValue(ItemsSourceProperty);
            set => SetValue(ItemsSourceProperty, value);
        }

        public static readonly DependencyProperty SelectedItemProperty =
            DependencyProperty.Register(
                nameof(SelectedItem),
                typeof(object),
                typeof(SettingDropdownRow),
                new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.BindsTwoWayByDefault));

        public object? SelectedItem
        {
            get => GetValue(SelectedItemProperty);
            set => SetValue(SelectedItemProperty, value);
        }

        public static readonly DependencyProperty SelectedIndexProperty =
            DependencyProperty.Register(
                nameof(SelectedIndex),
                typeof(int),
                typeof(SettingDropdownRow),
                new FrameworkPropertyMetadata(-1, FrameworkPropertyMetadataOptions.BindsTwoWayByDefault));

        public int SelectedIndex
        {
            get => (int)GetValue(SelectedIndexProperty);
            set => SetValue(SelectedIndexProperty, value);
        }

        public static readonly DependencyProperty DropdownWidthProperty =
            DependencyProperty.Register(
                nameof(DropdownWidth),
                typeof(double),
                typeof(SettingDropdownRow),
                new PropertyMetadata(double.NaN));

        public double DropdownWidth
        {
            get => (double)GetValue(DropdownWidthProperty);
            set => SetValue(DropdownWidthProperty, value);
        }

        public static readonly DependencyProperty DropdownMinWidthProperty =
            DependencyProperty.Register(
                nameof(DropdownMinWidth),
                typeof(double),
                typeof(SettingDropdownRow),
                new PropertyMetadata(110.0));

        public double DropdownMinWidth
        {
            get => (double)GetValue(DropdownMinWidthProperty);
            set => SetValue(DropdownMinWidthProperty, value);
        }

        public event SelectionChangedEventHandler? SelectionChanged;

        private void InnerComboBox_SelectionChanged(object sender, SelectionChangedEventArgs e)
        {
            SelectionChanged?.Invoke(this, e);
        }
    }
}
