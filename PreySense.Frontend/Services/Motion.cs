using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;

namespace PreySense.Frontend.Services;

/// <summary>Short, interruptible WPF transitions for template-owned visuals.</summary>
public static class Motion
{
    public static Duration Press { get; } = TimeSpan.FromMilliseconds(85);
    public static Duration Hover { get; } = TimeSpan.FromMilliseconds(120);
    public static Duration Selection { get; } = TimeSpan.FromMilliseconds(150);
    public static Duration Popup { get; } = TimeSpan.FromMilliseconds(150);
    public static Duration Content { get; } = TimeSpan.FromMilliseconds(165);
    public static Duration WindowEnter { get; } = TimeSpan.FromMilliseconds(185);
    public static Duration WindowExit { get; } = TimeSpan.FromMilliseconds(120);

    public static IEasingFunction EaseIn { get; } = CreateEase(EasingMode.EaseIn);
    public static IEasingFunction EaseOut { get; } = CreateEase(EasingMode.EaseOut);
    public static IEasingFunction EaseInOut { get; } = CreateEase(EasingMode.EaseInOut);
    private static bool _refreshingTheme;
    private static readonly DependencyProperty AnimationRevisionProperty = DependencyProperty.RegisterAttached(
        "AnimationRevision", typeof(int), typeof(Motion), new PropertyMetadata(0));

    internal static void SuspendBrushTransitionsForThemeChange()
    {
        if (_refreshingTheme || Application.Current?.Dispatcher is not { HasShutdownStarted: false } dispatcher)
            return;

        _refreshingTheme = true;
        dispatcher.BeginInvoke(DispatcherPriority.Background, () => _refreshingTheme = false);
    }

    private static CubicEase CreateEase(EasingMode mode)
    {
        var easing = new CubicEase { EasingMode = mode };
        easing.Freeze();
        return easing;
    }

    internal static bool IsAllowed(FrameworkElement element) =>
        !App.IsCaptureSession &&
        SystemParameters.ClientAreaAnimation && element.IsLoaded && element.IsVisible &&
        Window.GetWindow(element)?.WindowState != WindowState.Minimized;

    public static readonly DependencyProperty BackgroundProperty = DependencyProperty.RegisterAttached(
        "Background", typeof(Brush), typeof(Motion), new PropertyMetadata(null, OnBackgroundChanged));

    public static Brush? GetBackground(DependencyObject target) => (Brush?)target.GetValue(BackgroundProperty);
    public static void SetBackground(DependencyObject target, Brush? value) => target.SetValue(BackgroundProperty, value);

    private static void OnBackgroundChanged(DependencyObject target, DependencyPropertyChangedEventArgs args)
        => TransitionBrush(target, Border.BackgroundProperty, args.NewValue as Brush);

    public static readonly DependencyProperty OutlineProperty = DependencyProperty.RegisterAttached(
        "Outline", typeof(Brush), typeof(Motion), new PropertyMetadata(null, OnOutlineChanged));

    public static Brush? GetOutline(DependencyObject target) => (Brush?)target.GetValue(OutlineProperty);
    public static void SetOutline(DependencyObject target, Brush? value) => target.SetValue(OutlineProperty, value);

    private static void OnOutlineChanged(DependencyObject target, DependencyPropertyChangedEventArgs args)
        => TransitionBrush(target, Border.BorderBrushProperty, args.NewValue as Brush);

    private static void TransitionBrush(DependencyObject target, DependencyProperty property, Brush? value)
    {
        if (target is not Border border)
            return;

        if (_refreshingTheme || !border.IsEnabled || !IsAllowed(border) ||
            border.GetValue(property) is not SolidColorBrush previous || value is not SolidColorBrush next)
        {
            ApplyBrush(border, property, value);
            return;
        }

        // Bake brush Opacity into color alpha so a single ColorAnimation owns the fade.
        // Animating Color and Opacity together made midpoints look unexpectedly dim.
        Color from = EffectiveColor(previous);
        Color to = EffectiveColor(next);
        if (from == to)
        {
            ApplyBrush(border, property, value);
            return;
        }

        // Keep transparent endpoints in the same hue as the visible endpoint.
        // Otherwise WPF interpolates RGB towards an invisible color as well as fading alpha.
        if (from.A == 0)
            from = Color.FromArgb(0, to.R, to.G, to.B);
        if (to.A == 0)
            to = Color.FromArgb(0, from.R, from.G, from.B);

        // The base color is the destination even if WPF releases the clock before Completed.
        var brush = new SolidColorBrush(to);

        var animation = new ColorAnimation(from, to, Hover)
        {
            EasingFunction = EaseOut,
            FillBehavior = FillBehavior.HoldEnd
        };
        animation.Completed += (_, _) =>
        {
            if (ReferenceEquals(border.GetValue(property), brush))
                border.SetCurrentValue(property, value);
            brush.BeginAnimation(SolidColorBrush.ColorProperty, null);
        };
        brush.BeginAnimation(SolidColorBrush.ColorProperty, animation, HandoffBehavior.SnapshotAndReplace);
        border.SetCurrentValue(property, brush);
    }

    private static Color EffectiveColor(SolidColorBrush brush)
    {
        Color color = brush.Color;
        double opacity = brush.Opacity;
        if (opacity >= 1.0)
            return color;
        if (opacity <= 0.0)
            return Color.FromArgb(0, color.R, color.G, color.B);
        return Color.FromArgb((byte)Math.Clamp((int)Math.Round(color.A * opacity), 0, 255), color.R, color.G, color.B);
    }

    private static void ApplyBrush(Border border, DependencyProperty property, Brush? value)
        => border.SetCurrentValue(property, value);

    public static readonly DependencyProperty SegmentIndexProperty = DependencyProperty.RegisterAttached(
        "SegmentIndex", typeof(int), typeof(Motion), new PropertyMetadata(-1, OnSegmentIndexChanged));

    public static int GetSegmentIndex(DependencyObject target) => (int)target.GetValue(SegmentIndexProperty);
    public static void SetSegmentIndex(DependencyObject target, int value) => target.SetValue(SegmentIndexProperty, value);

    private static void OnSegmentIndexChanged(DependencyObject target, DependencyPropertyChangedEventArgs args)
    {
        if (target is not FrameworkElement indicator)
            return;

        if ((int)args.OldValue < 0 && (int)args.NewValue >= 0)
        {
            indicator.Loaded += OnIndicatorLoaded;
            indicator.SizeChanged += OnIndicatorSizeChanged;
            indicator.Unloaded += OnIndicatorUnloaded;
            indicator.IsVisibleChanged += OnIndicatorVisibilityChanged;
        }
        else if ((int)args.NewValue < 0)
        {
            indicator.Loaded -= OnIndicatorLoaded;
            indicator.SizeChanged -= OnIndicatorSizeChanged;
            indicator.Unloaded -= OnIndicatorUnloaded;
            indicator.IsVisibleChanged -= OnIndicatorVisibilityChanged;
        }
        PositionIndicator(indicator, animate: (int)args.OldValue >= 0);
    }

    private static void OnIndicatorLoaded(object sender, RoutedEventArgs args) =>
        PositionIndicator((FrameworkElement)sender, animate: false);

    private static void OnIndicatorSizeChanged(object sender, SizeChangedEventArgs args) =>
        PositionIndicator((FrameworkElement)sender, animate: false);

    private static void OnIndicatorUnloaded(object sender, RoutedEventArgs args) =>
        PositionIndicator((FrameworkElement)sender, animate: false);

    private static void OnIndicatorVisibilityChanged(object sender, DependencyPropertyChangedEventArgs args)
    {
        if (!(bool)args.NewValue)
            PositionIndicator((FrameworkElement)sender, animate: false);
    }

    private static void PositionIndicator(FrameworkElement indicator, bool animate)
    {
        if (indicator.RenderTransform is not TranslateTransform transform || transform.IsFrozen)
        {
            transform = new TranslateTransform();
            indicator.RenderTransform = transform;
        }
        double next = GetSegmentIndex(indicator) > 0
            ? indicator.ActualWidth + indicator.Margin.Left + indicator.Margin.Right
            : 0;
        double previous = transform.X;
        TransitionTransform(transform, TranslateTransform.XProperty, previous, next, animate && IsAllowed(indicator));
    }

    public static readonly DependencyProperty AngleProperty = DependencyProperty.RegisterAttached(
        "Angle", typeof(double), typeof(Motion), new PropertyMetadata(0d, OnAngleChanged));

    public static double GetAngle(DependencyObject target) => (double)target.GetValue(AngleProperty);
    public static void SetAngle(DependencyObject target, double value) => target.SetValue(AngleProperty, value);

    private static void OnAngleChanged(DependencyObject target, DependencyPropertyChangedEventArgs args)
    {
        if (target is not FrameworkElement element)
            return;
        if (element.RenderTransform is not RotateTransform rotation || rotation.IsFrozen)
        {
            rotation = new RotateTransform((double)args.OldValue);
            element.RenderTransform = rotation;
        }
        double previous = rotation.Angle;
        double next = (double)args.NewValue;
        TransitionTransform(rotation, RotateTransform.AngleProperty, previous, next, IsAllowed(element));
    }

    private static void TransitionTransform(Animatable transform, DependencyProperty property, double previous, double next, bool animate)
    {
        int revision = AdvanceRevision(transform);
        if (!animate || previous == next)
        {
            transform.BeginAnimation(property, null);
            transform.SetCurrentValue(property, next);
            return;
        }

        var animation = new DoubleAnimation(previous, next, Selection) { EasingFunction = EaseInOut };
        animation.Completed += (_, _) =>
        {
            if ((int)transform.GetValue(AnimationRevisionProperty) != revision)
                return;
            transform.BeginAnimation(property, null);
            transform.SetValue(property, next);
        };
        transform.BeginAnimation(property, animation, HandoffBehavior.SnapshotAndReplace);
    }

    public static readonly DependencyProperty SelectionVisibleProperty = DependencyProperty.RegisterAttached(
        "SelectionVisible", typeof(bool), typeof(Motion), new PropertyMetadata(false, OnSelectionVisibleChanged));

    public static bool GetSelectionVisible(DependencyObject target) =>
        (bool)target.GetValue(SelectionVisibleProperty);

    public static void SetSelectionVisible(DependencyObject target, bool value) =>
        target.SetValue(SelectionVisibleProperty, value);

    private static void OnSelectionVisibleChanged(DependencyObject target, DependencyPropertyChangedEventArgs args)
    {
        if (target is not Border indicator)
            return;

        int revision = AdvanceRevision(indicator);
        indicator.BeginAnimation(UIElement.OpacityProperty, null);
        bool selected = (bool)args.NewValue;
        indicator.Opacity = selected ? 1 : 0;
        if (!selected || !IsAllowed(indicator))
            return;

        var animation = new DoubleAnimation(0, 1, Selection) { FillBehavior = FillBehavior.Stop };
        animation.Completed += (_, _) =>
        {
            if ((int)indicator.GetValue(AnimationRevisionProperty) == revision)
                indicator.BeginAnimation(UIElement.OpacityProperty, null);
        };
        indicator.BeginAnimation(UIElement.OpacityProperty, animation);
    }

    public static readonly DependencyProperty HoverVisibleProperty = DependencyProperty.RegisterAttached(
        "HoverVisible", typeof(bool), typeof(Motion), new PropertyMetadata(false, OnHoverVisibleChanged));

    public static bool GetHoverVisible(DependencyObject target) => (bool)target.GetValue(HoverVisibleProperty);
    public static void SetHoverVisible(DependencyObject target, bool value) => target.SetValue(HoverVisibleProperty, value);

    private static void OnHoverVisibleChanged(DependencyObject target, DependencyPropertyChangedEventArgs args)
    {
        if (target is not FrameworkElement element)
            return;

        bool visible = (bool)args.NewValue;
        double targetOpacity = visible ? 1d : 0d;
        int revision = AdvanceRevision(element);

        if (!IsAllowed(element))
        {
            element.BeginAnimation(UIElement.OpacityProperty, null);
            element.Opacity = targetOpacity;
            return;
        }

        double currentOpacity = element.Opacity;
        if (Math.Abs(currentOpacity - targetOpacity) < 0.001)
        {
            element.BeginAnimation(UIElement.OpacityProperty, null);
            element.Opacity = targetOpacity;
            return;
        }

        var animation = new DoubleAnimation(currentOpacity, targetOpacity, visible ? Selection : Hover)
        {
            EasingFunction = visible ? EaseOut : EaseIn
        };
        animation.Completed += (_, _) =>
        {
            if ((int)element.GetValue(AnimationRevisionProperty) == revision)
            {
                element.BeginAnimation(UIElement.OpacityProperty, null);
                element.Opacity = targetOpacity;
            }
        };
        element.BeginAnimation(UIElement.OpacityProperty, animation, HandoffBehavior.SnapshotAndReplace);
    }

    public static readonly DependencyProperty SlideUpVisibleProperty = DependencyProperty.RegisterAttached(
        "SlideUpVisible", typeof(bool), typeof(Motion), new PropertyMetadata(false, OnSlideUpVisibleChanged));

    public static bool GetSlideUpVisible(DependencyObject target) => (bool)target.GetValue(SlideUpVisibleProperty);
    public static void SetSlideUpVisible(DependencyObject target, bool value) => target.SetValue(SlideUpVisibleProperty, value);

    private static void OnSlideUpVisibleChanged(DependencyObject target, DependencyPropertyChangedEventArgs args)
    {
        if (target is not FrameworkElement element)
            return;

        bool visible = (bool)args.NewValue;
        double targetOpacity = visible ? 1d : 0d;
        double targetY = visible ? 0d : 10d;
        int revision = AdvanceRevision(element);

        if (element.RenderTransform is not TranslateTransform transform || transform.IsFrozen)
        {
            transform = new TranslateTransform(0d, targetY);
            element.RenderTransform = transform;
        }

        if (!IsAllowed(element))
        {
            element.BeginAnimation(UIElement.OpacityProperty, null);
            element.Opacity = targetOpacity;
            transform.BeginAnimation(TranslateTransform.YProperty, null);
            transform.Y = targetY;
            return;
        }

        double currentOpacity = element.Opacity;
        double currentY = transform.Y;
        Duration duration = visible ? Selection : Hover;
        IEasingFunction easing = visible ? EaseOut : EaseIn;

        var opacityAnim = new DoubleAnimation(currentOpacity, targetOpacity, duration) { EasingFunction = easing };
        opacityAnim.Completed += (_, _) =>
        {
            if ((int)element.GetValue(AnimationRevisionProperty) == revision)
            {
                element.BeginAnimation(UIElement.OpacityProperty, null);
                element.Opacity = targetOpacity;
            }
        };
        element.BeginAnimation(UIElement.OpacityProperty, opacityAnim, HandoffBehavior.SnapshotAndReplace);

        var yAnim = new DoubleAnimation(currentY, targetY, duration) { EasingFunction = easing };
        yAnim.Completed += (_, _) =>
        {
            if ((int)element.GetValue(AnimationRevisionProperty) == revision)
            {
                transform.BeginAnimation(TranslateTransform.YProperty, null);
                transform.Y = targetY;
            }
        };
        transform.BeginAnimation(TranslateTransform.YProperty, yAnim, HandoffBehavior.SnapshotAndReplace);
    }

    private static int AdvanceRevision(DependencyObject target)
    {
        int revision = unchecked((int)target.GetValue(AnimationRevisionProperty) + 1);
        target.SetValue(AnimationRevisionProperty, revision);
        return revision;
    }

    private static readonly DependencyProperty ExpandRevisionProperty = DependencyProperty.RegisterAttached(
        "ExpandRevision", typeof(int), typeof(Motion), new PropertyMetadata(0));

    private static int AdvanceExpandRevision(DependencyObject target)
    {
        int revision = unchecked((int)target.GetValue(ExpandRevisionProperty) + 1);
        target.SetValue(ExpandRevisionProperty, revision);
        return revision;
    }

    public static readonly DependencyProperty IsExpandedProperty = DependencyProperty.RegisterAttached(
        "IsExpanded", typeof(bool?), typeof(Motion), new PropertyMetadata(null, OnIsExpandedChanged));

    public static bool? GetIsExpanded(DependencyObject target) => (bool?)target.GetValue(IsExpandedProperty);
    public static void SetIsExpanded(DependencyObject target, bool? value) => target.SetValue(IsExpandedProperty, value);

    private static void OnIsExpandedChanged(DependencyObject target, DependencyPropertyChangedEventArgs args)
    {
        if (target is not FrameworkElement element || args.NewValue is not bool expanded)
            return;

        int revision = AdvanceExpandRevision(element);
        bool canAnimate = args.OldValue is not null &&
                          SystemParameters.ClientAreaAnimation &&
                          element.IsLoaded &&
                          Window.GetWindow(element)?.WindowState != WindowState.Minimized;

        if (!canAnimate)
        {
            ApplyExpandedImmediate(element, expanded);
            return;
        }

        if (expanded)
            AnimateExpand(element, revision);
        else
            AnimateCollapse(element, revision);
    }

    private static void ApplyExpandedImmediate(FrameworkElement element, bool expanded)
    {
        element.BeginAnimation(FrameworkElement.HeightProperty, null);
        element.ClearValue(FrameworkElement.HeightProperty);
        element.BeginAnimation(UIElement.OpacityProperty, null);
        element.ClearValue(UIElement.OpacityProperty);
        element.Visibility = expanded ? Visibility.Visible : Visibility.Collapsed;
    }

    private static void AnimateExpand(FrameworkElement element, int revision)
    {
        double fromHeight = element.Visibility == Visibility.Visible ? element.ActualHeight : 0;
        double fromOpacity = element.Visibility == Visibility.Visible ? element.Opacity : 0;

        element.ClipToBounds = true;
        element.Visibility = Visibility.Visible;
        element.BeginAnimation(FrameworkElement.HeightProperty, null);
        element.ClearValue(FrameworkElement.HeightProperty);

        double availableWidth = element.Parent is FrameworkElement parent && parent.ActualWidth > 0
            ? Math.Max(0, parent.ActualWidth - element.Margin.Left - element.Margin.Right)
            : double.PositiveInfinity;
        element.Measure(new Size(availableWidth, double.PositiveInfinity));
        double targetHeight = element.DesiredSize.Height;

        if (targetHeight <= 0)
        {
            element.BeginAnimation(UIElement.OpacityProperty, null);
            element.ClearValue(UIElement.OpacityProperty);
            return;
        }

        element.Height = fromHeight;
        var heightAnim = new DoubleAnimation(fromHeight, targetHeight, Content)
        {
            EasingFunction = EaseOut
        };
        heightAnim.Completed += (_, _) =>
        {
            if ((int)element.GetValue(ExpandRevisionProperty) != revision)
                return;
            element.BeginAnimation(FrameworkElement.HeightProperty, null);
            element.ClearValue(FrameworkElement.HeightProperty);
        };
        element.BeginAnimation(FrameworkElement.HeightProperty, heightAnim, HandoffBehavior.SnapshotAndReplace);

        element.BeginAnimation(UIElement.OpacityProperty, null);
        var opacityAnim = new DoubleAnimation(fromOpacity, 1.0, Content)
        {
            EasingFunction = EaseOut,
            FillBehavior = FillBehavior.Stop
        };
        opacityAnim.Completed += (_, _) =>
        {
            if ((int)element.GetValue(ExpandRevisionProperty) == revision)
            {
                element.BeginAnimation(UIElement.OpacityProperty, null);
                element.ClearValue(UIElement.OpacityProperty);
            }
        };
        element.BeginAnimation(UIElement.OpacityProperty, opacityAnim, HandoffBehavior.SnapshotAndReplace);
    }

    private static void AnimateCollapse(FrameworkElement element, int revision)
    {
        if (!element.IsVisible || element.ActualHeight <= 0)
        {
            ApplyExpandedImmediate(element, expanded: false);
            return;
        }

        double fromHeight = element.ActualHeight;
        double fromOpacity = element.Opacity;

        element.ClipToBounds = true;
        element.Height = fromHeight;

        var heightAnim = new DoubleAnimation(fromHeight, 0, WindowExit)
        {
            EasingFunction = EaseIn
        };
        heightAnim.Completed += (_, _) =>
        {
            if ((int)element.GetValue(ExpandRevisionProperty) != revision)
                return;
            ApplyExpandedImmediate(element, expanded: false);
        };
        element.BeginAnimation(FrameworkElement.HeightProperty, heightAnim, HandoffBehavior.SnapshotAndReplace);

        var opacityAnim = new DoubleAnimation(fromOpacity, 0, WindowExit)
        {
            EasingFunction = EaseIn
        };
        element.BeginAnimation(UIElement.OpacityProperty, opacityAnim, HandoffBehavior.SnapshotAndReplace);
    }

    public static readonly DependencyProperty RevealProperty = DependencyProperty.RegisterAttached(
        "Reveal", typeof(bool), typeof(Motion), new PropertyMetadata(false, OnRevealChanged));

    public static bool GetReveal(DependencyObject target) => (bool)target.GetValue(RevealProperty);
    public static void SetReveal(DependencyObject target, bool value) => target.SetValue(RevealProperty, value);

    private static void OnRevealChanged(DependencyObject target, DependencyPropertyChangedEventArgs args)
    {
        if (target is not FrameworkElement element)
            return;
        if ((bool)args.NewValue)
            element.IsVisibleChanged += OnRevealVisibilityChanged;
        else
        {
            element.IsVisibleChanged -= OnRevealVisibilityChanged;
            AdvanceRevision(element);
            element.BeginAnimation(UIElement.OpacityProperty, null);
        }
    }

    private static void OnRevealVisibilityChanged(object sender, DependencyPropertyChangedEventArgs args)
    {
        var element = (FrameworkElement)sender;
        if (GetIsExpanded(element) is not null)
            return;
        PlayReveal(element);
    }

    internal static void PlayReveal(FrameworkElement element)
    {
        double previous = element.Opacity;
        int revision = AdvanceRevision(element);
        element.BeginAnimation(UIElement.OpacityProperty, null);
        if (!IsAllowed(element))
            return;
        var animation = new DoubleAnimation(Math.Min(previous, 0.80), element.Opacity, Content)
        {
            EasingFunction = EaseOut,
            FillBehavior = FillBehavior.Stop
        };
        animation.Completed += (_, _) =>
        {
            if ((int)element.GetValue(AnimationRevisionProperty) == revision)
                element.BeginAnimation(UIElement.OpacityProperty, null);
        };
        element.BeginAnimation(UIElement.OpacityProperty, animation);
    }
}
