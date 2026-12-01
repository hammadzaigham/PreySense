using System.Windows;
using System.Windows.Controls;

namespace PreySense.Frontend.Services;

/// <summary>
/// Wires template-embedded clear buttons inside shared search TextBoxes.
/// </summary>
public static class SearchBoxBehavior
{
    public static readonly DependencyProperty IsClearButtonProperty = DependencyProperty.RegisterAttached(
        "IsClearButton",
        typeof(bool),
        typeof(SearchBoxBehavior),
        new PropertyMetadata(false, OnIsClearButtonChanged));

    public static bool GetIsClearButton(DependencyObject target) => (bool)target.GetValue(IsClearButtonProperty);

    public static void SetIsClearButton(DependencyObject target, bool value) => target.SetValue(IsClearButtonProperty, value);

    private static void OnIsClearButtonChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is not Button button)
            return;

        button.Click -= OnClearButtonClick;
        if (e.NewValue is true)
            button.Click += OnClearButtonClick;
    }

    private static void OnClearButtonClick(object sender, RoutedEventArgs e)
    {
        if (sender is Button { TemplatedParent: TextBox textBox })
        {
            textBox.Clear();
            textBox.Focus();
            e.Handled = true;
        }
    }
}
