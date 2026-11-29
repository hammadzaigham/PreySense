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
    private static readonly Duration EnterOpacityDuration = new(TimeSpan.FromMilliseconds(135));
    private static readonly Duration EnterMotionDuration = new(TimeSpan.FromMilliseconds(155));
    private static readonly Duration ExitDuration = new(TimeSpan.FromMilliseconds(90));
    private const double HiddenScale = 0.985;
    private const double EnterOffsetY = 6.0;
    private const double ExitOffsetY = 4.0;

    private static readonly DependencyProperty GenerationProperty = DependencyProperty.RegisterAttached(
        "Generation", typeof(long), typeof(WindowTransition), new PropertyMetadata(0L));

    private static readonly DependencyProperty IsExitingProperty = DependencyProperty.RegisterAttached(
        "IsExiting", typeof(bool), typeof(WindowTransition), new PropertyMetadata(false));

    private static readonly DependencyProperty TransformStateProperty = DependencyProperty.RegisterAttached(
        "TransformState", typeof(TransitionTransforms), typeof(WindowTransition));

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

    public static void PrepareEnter(Window window)
    {
        if (window.IsVisible || window.Content is not FrameworkElement root)
            return;

        long generation = NextGeneration(window);
        window.SetValue(IsExitingProperty, false);
        _ = generation;

        var transforms = EnsureTransforms(root);
        ClearAnimations(root, transforms);
        root.Opacity = 0.0;
        transforms.Scale.ScaleX = HiddenScale;
        transforms.Scale.ScaleY = HiddenScale;
        transforms.Translate.Y = EnterOffsetY;
    }

    public static void PlayEnter(Window window)
    {
        if (window.Content is not FrameworkElement root)
            return;

        bool wasExiting = (bool)window.GetValue(IsExitingProperty);
        if (window.IsVisible && !wasExiting && root.Opacity >= 0.99)
            return;

        long generation = NextGeneration(window);
        window.SetValue(IsExitingProperty, false);

        var transforms = EnsureTransforms(root);
        double startOpacity = double.IsNaN(root.Opacity) ? 0.0 : Math.Clamp(root.Opacity, 0.0, 1.0);
        if (startOpacity >= 0.99 && !wasExiting)
        {
            startOpacity = 0.0;
            root.Opacity = 0.0;
            transforms.Scale.ScaleX = HiddenScale;
            transforms.Scale.ScaleY = HiddenScale;
            transforms.Translate.Y = EnterOffsetY;
        }

        var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
        var opacityAnim = new DoubleAnimation(startOpacity, 1.0, EnterOpacityDuration) { EasingFunction = ease };
        var scaleXAnim = new DoubleAnimation(transforms.Scale.ScaleX, 1.0, EnterMotionDuration) { EasingFunction = ease };
        var scaleYAnim = new DoubleAnimation(transforms.Scale.ScaleY, 1.0, EnterMotionDuration) { EasingFunction = ease };
        var translateAnim = new DoubleAnimation(transforms.Translate.Y, 0.0, EnterMotionDuration) { EasingFunction = ease };

        translateAnim.Completed += (_, _) =>
        {
            if (GetGeneration(window) != generation)
                return;

            ClearAnimations(root, transforms);
            ResetToIdentity(root, transforms);
        };

        root.BeginAnimation(UIElement.OpacityProperty, opacityAnim, HandoffBehavior.SnapshotAndReplace);
        transforms.Scale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleXAnim, HandoffBehavior.SnapshotAndReplace);
        transforms.Scale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleYAnim, HandoffBehavior.SnapshotAndReplace);
        transforms.Translate.BeginAnimation(TranslateTransform.YProperty, translateAnim, HandoffBehavior.SnapshotAndReplace);
    }

    public static void PlayExit(Window window, Func<bool> shouldCommit, Action commitHide)
    {
        if (!window.IsVisible)
        {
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
        var ease = new CubicEase { EasingMode = EasingMode.EaseIn };
        var opacityAnim = new DoubleAnimation(root.Opacity, 0.0, ExitDuration) { EasingFunction = ease };
        var scaleXAnim = new DoubleAnimation(transforms.Scale.ScaleX, HiddenScale, ExitDuration) { EasingFunction = ease };
        var scaleYAnim = new DoubleAnimation(transforms.Scale.ScaleY, HiddenScale, ExitDuration) { EasingFunction = ease };
        var translateAnim = new DoubleAnimation(transforms.Translate.Y, ExitOffsetY, ExitDuration) { EasingFunction = ease };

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
