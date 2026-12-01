using System;
using System.Windows;
using System.Windows.Controls.Primitives;
using System.Windows.Input;

namespace PreySense.Frontend.Services;

/// <summary>
/// Tracks application-wide input modality so focus outlines appear only during
/// keyboard or controller navigation and are suppressed for mouse, programmatic,
/// and window-activation focus changes.
/// </summary>
public static class DashboardNavigationFocus
{
    private const long NavigationGestureWindowMs = 100;

    private static bool _isKeyboardNavigationActive;
    private static long _navigationInputActiveUntilMs;

    static DashboardNavigationFocus()
    {
        EventManager.RegisterClassHandler(
            typeof(UIElement),
            UIElement.PreviewMouseDownEvent,
            new MouseButtonEventHandler(OnAnyPreviewPointerDown),
            handledEventsToo: true);
        EventManager.RegisterClassHandler(
            typeof(UIElement),
            UIElement.PreviewTouchDownEvent,
            new EventHandler<TouchEventArgs>(OnAnyPreviewPointerDown),
            handledEventsToo: true);
        EventManager.RegisterClassHandler(
            typeof(UIElement),
            UIElement.PreviewStylusDownEvent,
            new StylusDownEventHandler(OnAnyPreviewPointerDown),
            handledEventsToo: true);
        EventManager.RegisterClassHandler(
            typeof(UIElement),
            UIElement.PreviewKeyDownEvent,
            new KeyEventHandler(OnAnyPreviewKeyDown),
            handledEventsToo: true);
        EventManager.RegisterClassHandler(
            typeof(UIElement),
            UIElement.GotKeyboardFocusEvent,
            new KeyboardFocusChangedEventHandler(OnAnyGotKeyboardFocus),
            handledEventsToo: true);
        EventManager.RegisterClassHandler(
            typeof(Window),
            FrameworkElement.LoadedEvent,
            new RoutedEventHandler(OnWindowLoaded),
            handledEventsToo: true);
    }

    public static void Initialize()
    {
        // Ensures the static constructor has registered global class handlers before any window loads.
    }

    public static bool IsKeyboardNavigationActive
    {
        get => _isKeyboardNavigationActive;
        private set
        {
            if (_isKeyboardNavigationActive == value)
                return;
            _isKeyboardNavigationActive = value;
            IsKeyboardNavigationActiveChanged?.Invoke(null, EventArgs.Empty);
        }
    }

    public static event EventHandler? IsKeyboardNavigationActiveChanged;

    public static void NotifyControllerNavigation()
    {
        _navigationInputActiveUntilMs = Environment.TickCount64 + NavigationGestureWindowMs;
        IsKeyboardNavigationActive = true;
    }

    internal static void ResetForWindowActivation()
    {
        _navigationInputActiveUntilMs = 0;
        IsKeyboardNavigationActive = false;
    }

    public static readonly DependencyProperty TrackPointerPressProperty = DependencyProperty.RegisterAttached(
        "TrackPointerPress", typeof(bool), typeof(DashboardNavigationFocus),
        new PropertyMetadata(false));

    public static bool GetTrackPointerPress(DependencyObject target) => (bool)target.GetValue(TrackPointerPressProperty);
    public static void SetTrackPointerPress(DependencyObject target, bool value) => target.SetValue(TrackPointerPressProperty, value);

    private static readonly DependencyPropertyKey PointerPressedPropertyKey = DependencyProperty.RegisterAttachedReadOnly(
        "PointerPressed", typeof(bool), typeof(DashboardNavigationFocus), new PropertyMetadata(false));

    public static readonly DependencyProperty PointerPressedProperty = PointerPressedPropertyKey.DependencyProperty;
    public static bool GetPointerPressed(DependencyObject target) => (bool)target.GetValue(PointerPressedProperty);

    private static void OnAnyPreviewPointerDown(object? sender, RoutedEventArgs args)
    {
        _navigationInputActiveUntilMs = 0;
        IsKeyboardNavigationActive = false;
    }

    private static void OnAnyPreviewKeyDown(object sender, KeyEventArgs args)
    {
        if (!IsKeyboardNavigationGesture(args))
            return;

        _navigationInputActiveUntilMs = Environment.TickCount64 + NavigationGestureWindowMs;
        IsKeyboardNavigationActive = true;
    }

    private static void OnAnyGotKeyboardFocus(object sender, KeyboardFocusChangedEventArgs args)
    {
        if (Mouse.LeftButton == MouseButtonState.Pressed ||
            Mouse.RightButton == MouseButtonState.Pressed ||
            Mouse.MiddleButton == MouseButtonState.Pressed)
        {
            _navigationInputActiveUntilMs = 0;
            IsKeyboardNavigationActive = false;
            return;
        }

        if (Environment.TickCount64 > _navigationInputActiveUntilMs)
        {
            IsKeyboardNavigationActive = false;
        }
    }

    private static void OnWindowLoaded(object sender, RoutedEventArgs args)
    {
        if (sender is not Window window)
            return;

        window.Activated -= OnWindowActivatedOrDeactivated;
        window.Activated += OnWindowActivatedOrDeactivated;
        window.Deactivated -= OnWindowActivatedOrDeactivated;
        window.Deactivated += OnWindowActivatedOrDeactivated;
        window.Closed -= OnWindowClosed;
        window.Closed += OnWindowClosed;
    }

    private static void OnWindowActivatedOrDeactivated(object? sender, EventArgs args)
        => ResetForWindowActivation();

    private static void OnWindowClosed(object? sender, EventArgs args)
    {
        if (sender is not Window window)
            return;

        window.Activated -= OnWindowActivatedOrDeactivated;
        window.Deactivated -= OnWindowActivatedOrDeactivated;
        window.Closed -= OnWindowClosed;
    }

    private static bool IsKeyboardNavigationGesture(KeyEventArgs args)
    {
        if (args.Key == Key.F && (Keyboard.Modifiers & ModifierKeys.Control) == ModifierKeys.Control)
            return true;

        if (args.OriginalSource is TextBoxBase or System.Windows.Controls.PasswordBox &&
            args.Key is Key.Left or Key.Right or Key.Home or Key.End)
        {
            return false;
        }

        return args.Key is
            Key.Tab or Key.Up or Key.Down or Key.Left or Key.Right or
            Key.Home or Key.End or Key.PageUp or Key.PageDown or
            Key.F6 or Key.System;
    }
}
