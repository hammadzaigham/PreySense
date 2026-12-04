using System;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Animation;

namespace PreySense.Frontend.Services;

/// <summary>
/// Smoothly animates a window's root content on show/restore and hide without
/// requiring <see cref="Window.AllowsTransparency"/> (preserving DWM shadow and acrylic).
/// </summary>
public static class WindowTransition
{
    private const double HiddenScale = 0.995;
    private const double EnterOffsetY = 4.0;
    private const double ExitOffsetY = 4.0;

    private static readonly DependencyProperty GenerationProperty = DependencyProperty.RegisterAttached(
        "Generation", typeof(long), typeof(WindowTransition), new PropertyMetadata(0L));

    private static readonly DependencyProperty IsExitingProperty = DependencyProperty.RegisterAttached(
        "IsExiting", typeof(bool), typeof(WindowTransition), new PropertyMetadata(false));

    private static readonly DependencyProperty TransformStateProperty = DependencyProperty.RegisterAttached(
        "TransformState", typeof(TransitionTransforms), typeof(WindowTransition));

    private static readonly DependencyProperty PreparedEnterProperty = DependencyProperty.RegisterAttached(
        "PreparedEnter", typeof(bool), typeof(WindowTransition), new PropertyMetadata(false));

    private sealed class TransitionTransforms
    {
        public ScaleTransform Scale { get; } = new(1.0, 1.0);
        public TranslateTransform Translate { get; } = new(0.0, 0.0);
        public TransformGroup Group { get; }

        public TransitionTransforms()
        {
            Group = new TransformGroup();
            Group.Children.Add(Scale);
            Group.Children.Add(Translate);
        }
    }

    public static void PrepareEnter(Window window, bool scaleContent = true)
    {
        if (App.IsCaptureSession || !SystemParameters.ClientAreaAnimation || window.WindowState == WindowState.Minimized ||
            window.IsVisible || window.Content is not FrameworkElement root)
            return;

        NextGeneration(window);
        window.SetValue(IsExitingProperty, false);

        var transforms = EnsureTransforms(root);
        ClearAnimations(root, transforms);
        // Keep content fully opaque. Fading from ~0.78 against a late CompositionTarget
        // clear color is the intermittent white first-frame flash.
        root.Opacity = 1.0;
        transforms.Scale.ScaleX = scaleContent ? HiddenScale : 1.0;
        transforms.Scale.ScaleY = transforms.Scale.ScaleX;
        transforms.Translate.Y = EnterOffsetY;
        window.SetValue(PreparedEnterProperty, true);
    }

    public static void PrepareModal(Window window)
    {
        PrepareEnter(window);
        window.Loaded += PlayModalEntrance;
        window.Closed += OnModalClosed;
    }

    private static void PlayModalEntrance(object sender, RoutedEventArgs args)
    {
        var window = (Window)sender;
        window.Loaded -= PlayModalEntrance;
        PlayEnter(window);
    }

    private static void OnModalClosed(object? sender, EventArgs args)
    {
        var window = (Window)sender!;
        window.Loaded -= PlayModalEntrance;
        window.Closed -= OnModalClosed;
        Cancel(window);
    }

    public static void PlayEnter(Window window, bool restoredFromMinimized = false, Action? complete = null)
    {
        if (window.Content is not FrameworkElement root)
        {
            complete?.Invoke();
            return;
        }

        if (App.IsCaptureSession || !SystemParameters.ClientAreaAnimation || window.WindowState == WindowState.Minimized)
        {
            Cancel(window);
            complete?.Invoke();
            return;
        }

        bool wasExiting = (bool)window.GetValue(IsExitingProperty);
        bool prepared = (bool)window.GetValue(PreparedEnterProperty);
        window.SetValue(PreparedEnterProperty, false);
        var transforms = EnsureTransforms(root);
        bool needsMotion = wasExiting || restoredFromMinimized || prepared
            || Math.Abs(transforms.Scale.ScaleX - 1.0) > 0.0005
            || Math.Abs(transforms.Translate.Y) > 0.0005;
        if (window.IsVisible && !needsMotion && root.Opacity >= 0.99)
        {
            complete?.Invoke();
            return;
        }

        long generation = NextGeneration(window);
        window.SetValue(IsExitingProperty, false);

        // Opacity stays at 1 — motion is scale/translate only to avoid white clear-color bleed.
        root.Opacity = 1.0;
        if (!prepared && !wasExiting)
        {
            transforms.Scale.ScaleX = HiddenScale;
            transforms.Scale.ScaleY = HiddenScale;
            transforms.Translate.Y = EnterOffsetY;
        }

        var scaleXAnim = new DoubleAnimation(transforms.Scale.ScaleX, 1.0, Motion.WindowEnter) { EasingFunction = Motion.EaseOut };
        var scaleYAnim = new DoubleAnimation(transforms.Scale.ScaleY, 1.0, Motion.WindowEnter) { EasingFunction = Motion.EaseOut };
        var translateAnim = new DoubleAnimation(transforms.Translate.Y, 0.0, Motion.WindowEnter) { EasingFunction = Motion.EaseOut };

        translateAnim.Completed += (_, _) =>
        {
            if (GetGeneration(window) != generation)
                return;

            ClearAnimations(root, transforms);
            ResetToIdentity(root, transforms);
            complete?.Invoke();
        };

        root.BeginAnimation(UIElement.OpacityProperty, null);
        if (transforms.Scale.ScaleX != 1.0 || transforms.Scale.ScaleY != 1.0)
        {
            transforms.Scale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleXAnim, HandoffBehavior.SnapshotAndReplace);
            transforms.Scale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleYAnim, HandoffBehavior.SnapshotAndReplace);
        }
        transforms.Translate.BeginAnimation(TranslateTransform.YProperty, translateAnim, HandoffBehavior.SnapshotAndReplace);
    }

    public static void PlayExit(Window window, Func<bool> shouldCommit, Action commitHide)
    {
        if (App.IsCaptureSession || !SystemParameters.ClientAreaAnimation || !window.IsVisible || window.WindowState == WindowState.Minimized)
        {
            Cancel(window);
            if (shouldCommit())
                commitHide();
            return;
        }

        if (window.Content is not FrameworkElement root)
        {
            if (shouldCommit())
                commitHide();
            return;
        }

        long generation = NextGeneration(window);
        window.SetValue(IsExitingProperty, true);

        var transforms = EnsureTransforms(root);
        var ease = Motion.EaseIn;
        var opacityAnim = new DoubleAnimation(root.Opacity, 0.0, Motion.WindowExit) { EasingFunction = ease };
        var scaleXAnim = new DoubleAnimation(transforms.Scale.ScaleX, HiddenScale, Motion.WindowExit) { EasingFunction = ease };
        var scaleYAnim = new DoubleAnimation(transforms.Scale.ScaleY, HiddenScale, Motion.WindowExit) { EasingFunction = ease };
        var translateAnim = new DoubleAnimation(transforms.Translate.Y, ExitOffsetY, Motion.WindowExit) { EasingFunction = ease };

        opacityAnim.Completed += (_, _) =>
        {
            if (GetGeneration(window) != generation)
                return;

            window.SetValue(IsExitingProperty, false);
            if (shouldCommit())
                commitHide();

            ClearAnimations(root, transforms);
            ResetToIdentity(root, transforms);
        };

        root.BeginAnimation(UIElement.OpacityProperty, opacityAnim, HandoffBehavior.SnapshotAndReplace);
        transforms.Scale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleXAnim, HandoffBehavior.SnapshotAndReplace);
        transforms.Scale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleYAnim, HandoffBehavior.SnapshotAndReplace);
        transforms.Translate.BeginAnimation(TranslateTransform.YProperty, translateAnim, HandoffBehavior.SnapshotAndReplace);
    }

    public static void Cancel(Window window)
    {
        NextGeneration(window);
        window.SetValue(IsExitingProperty, false);
        window.SetValue(PreparedEnterProperty, false);
        if (window.Content is not FrameworkElement root)
            return;

        if (root.GetValue(TransformStateProperty) is TransitionTransforms transforms)
        {
            ClearAnimations(root, transforms);
            ResetToIdentity(root, transforms);
        }
        else
        {
            root.BeginAnimation(UIElement.OpacityProperty, null);
            root.Opacity = 1.0;
        }
    }

    private static TransitionTransforms EnsureTransforms(FrameworkElement root)
    {
        if (root.GetValue(TransformStateProperty) is TransitionTransforms existing
            && ReferenceEquals(root.RenderTransform, existing.Group))
            return existing;

        var transforms = new TransitionTransforms();
        root.RenderTransformOrigin = new Point(0.5, 0.5);
        root.RenderTransform = transforms.Group;
        root.SetValue(TransformStateProperty, transforms);
        return transforms;
    }

    private static void ClearAnimations(FrameworkElement root, TransitionTransforms transforms)
    {
        root.BeginAnimation(UIElement.OpacityProperty, null);
        transforms.Scale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        transforms.Scale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        transforms.Translate.BeginAnimation(TranslateTransform.YProperty, null);
    }

    private static void ResetToIdentity(FrameworkElement root, TransitionTransforms transforms)
    {
        root.Opacity = 1.0;
        transforms.Scale.ScaleX = 1.0;
        transforms.Scale.ScaleY = 1.0;
        transforms.Translate.Y = 0.0;
    }

    private static long GetGeneration(Window window) => (long)window.GetValue(GenerationProperty);

    private static long NextGeneration(Window window)
    {
        long next = GetGeneration(window) + 1;
        window.SetValue(GenerationProperty, next);
        return next;
    }
}
