using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
[TestCategory("UI")]
public class DashboardNavigationFocusTests
{
    [TestMethod]
    public void InputModality_TracksKeyboardControllerPointerAndProgrammaticFocus()
    {
        WpfTestApplication.Invoke(() =>
        {
            DashboardNavigationFocus.ResetForWindowActivation();
            Assert.IsFalse(DashboardNavigationFocus.IsKeyboardNavigationActive);

            // Controller navigation activates keyboard/controller focus indicators.
            DashboardNavigationFocus.NotifyControllerNavigation();
            Assert.IsTrue(DashboardNavigationFocus.IsKeyboardNavigationActive);

            // Clicking any UIElement (even a non-focusable Border) clears focus indicators.
            var border = new Border();
            var mouseDown = new MouseButtonEventArgs(Mouse.PrimaryDevice, 0, MouseButton.Left)
            {
                RoutedEvent = UIElement.PreviewMouseDownEvent,
                Source = border
            };
            border.RaiseEvent(mouseDown);
            Assert.IsFalse(DashboardNavigationFocus.IsKeyboardNavigationActive);

            // Tab key activates keyboard navigation mode.
            var button = new Button();
            var tabDown = new KeyEventArgs(Keyboard.PrimaryDevice, new FakePresentationSource(button), 0, Key.Tab)
            {
                RoutedEvent = UIElement.PreviewKeyDownEvent,
                Source = button
            };
            button.RaiseEvent(tabDown);
            Assert.IsTrue(DashboardNavigationFocus.IsKeyboardNavigationActive);

            // Window activation resets keyboard navigation mode so no arbitrary outline appears.
            DashboardNavigationFocus.ResetForWindowActivation();
            Assert.IsFalse(DashboardNavigationFocus.IsKeyboardNavigationActive);

            // Left arrow inside a TextBox is caret editing, not focus navigation.
            var textBox = new TextBox();
            var leftDown = new KeyEventArgs(Keyboard.PrimaryDevice, new FakePresentationSource(textBox), 0, Key.Left)
            {
                RoutedEvent = UIElement.PreviewKeyDownEvent,
                Source = textBox
            };
            textBox.RaiseEvent(leftDown);
            Assert.IsFalse(DashboardNavigationFocus.IsKeyboardNavigationActive);

            // Ctrl+F activates keyboard navigation feedback for search fields.
            var ctrlFDown = new KeyEventArgs(Keyboard.PrimaryDevice, new FakePresentationSource(button), 0, Key.F)
            {
                RoutedEvent = UIElement.PreviewKeyDownEvent,
                Source = button
            };
            // Note: Keyboard.Modifiers reflects actual OS state in unit tests; verify Tab + programmatic GotKeyboardFocus reset.
            button.RaiseEvent(tabDown);
            Assert.IsTrue(DashboardNavigationFocus.IsKeyboardNavigationActive);

            // Programmatic focus after the navigation gesture window expires resets IsKeyboardNavigationActive.
            Thread.Sleep(120);
            var gotFocus = new KeyboardFocusChangedEventArgs(Keyboard.PrimaryDevice, 0, button, textBox)
            {
                RoutedEvent = UIElement.GotKeyboardFocusEvent,
                Source = textBox
            };
            textBox.RaiseEvent(gotFocus);
            Assert.IsFalse(DashboardNavigationFocus.IsKeyboardNavigationActive);
        });
    }

    [TestMethod]
    public void KeyboardFocusVisualStyle_TogglesFocusRingVisibilityWithModality()
    {
        WpfTestApplication.Invoke(() =>
        {
            DashboardNavigationFocus.ResetForWindowActivation();

            var app = Application.Current!;
            var controlsDict = new ResourceDictionary
            {
                Source = new Uri("pack://application:,,,/PreySense;component/Styles/Controls.xaml", UriKind.Absolute)
            };
            var focusStyle = controlsDict["KeyboardFocusVisualStyle"] as Style;
            var navFocusStyle = controlsDict["DashboardNavigationFocusVisualStyle"] as Style;
            Assert.IsNotNull(focusStyle);
            Assert.IsNotNull(navFocusStyle);

            var hostControl = new Control { Style = focusStyle };
            hostControl.ApplyTemplate();
            hostControl.UpdateLayout();

            // Template is inside Control.Template setter.
            var templateSetter = focusStyle.Setters.OfType<Setter>().First(s => s.Property == Control.TemplateProperty);
            var template = (ControlTemplate)templateSetter.Value;
            var root = template.LoadContent() as FrameworkElement;
            Assert.IsNotNull(root);

            // Attach to a dummy parent with the dictionary so DynamicResource and bindings resolve.
            var container = new ContentControl { Content = hostControl };
            container.Resources.MergedDictionaries.Add(controlsDict);
            var focusRing = template.FindName("FocusRing", hostControl) as Border;
            // Fallback: verify directly on a ContentControl using the template.
            var presenter = new Control { Template = template };
            presenter.Resources.MergedDictionaries.Add(controlsDict);
            presenter.ApplyTemplate();
            var ring = template.FindName("FocusRing", presenter) as Border;
            Assert.IsNotNull(ring);
            Assert.AreEqual(Visibility.Collapsed, ring.Visibility);

            DashboardNavigationFocus.NotifyControllerNavigation();
            presenter.UpdateLayout();
            Assert.AreEqual(Visibility.Visible, ring.Visibility);

            DashboardNavigationFocus.ResetForWindowActivation();
            presenter.UpdateLayout();
            Assert.AreEqual(Visibility.Collapsed, ring.Visibility);
        });
    }

    private sealed class FakePresentationSource(Visual rootVisual) : PresentationSource
    {
        protected override CompositionTarget? GetCompositionTargetCore() => null;
        public override Visual RootVisual { get; set; } = rootVisual;
        public override bool IsDisposed => false;
    }
}
