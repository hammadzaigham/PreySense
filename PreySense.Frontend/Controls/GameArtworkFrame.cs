using System.Windows;
using System.Windows.Controls;

namespace PreySense.Frontend.Controls;

/// <summary>Reserves an aspect-locked artwork slot (460:215 default, or 2:3 when <see cref="IsPortrait"/> is true) with device-pixel-aligned clipping.</summary>
public sealed class GameArtworkFrame : Border
{
    public const double AspectRatio = 460d / 215d;
    public const double PortraitAspectRatio = 2d / 3d;

    public static readonly DependencyProperty IsPortraitProperty = DependencyProperty.Register(
        nameof(IsPortrait),
        typeof(bool),
        typeof(GameArtworkFrame),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsMeasure));

    public bool IsPortrait
    {
        get => (bool)GetValue(IsPortraitProperty);
        set => SetValue(IsPortraitProperty, value);
    }

    public GameArtworkFrame()
    {
        UseLayoutRounding = true;
        SnapsToDevicePixels = true;
        ClipToBounds = true;
        CornerRadius = new CornerRadius(7, 7, 0, 0);
        // Darker letterbox behind Uniform artwork; theme-aware.
        if (Background is null)
            SetResourceReference(BackgroundProperty, "CardBgBrush");
    }

    protected override Size MeasureOverride(Size constraint)
    {
        if (!double.IsFinite(constraint.Width) || constraint.Width <= 0)
            return base.MeasureOverride(constraint);

        double ratio = IsPortrait ? PortraitAspectRatio : AspectRatio;
        double width = constraint.Width;
        double height = Math.Min(
            double.IsFinite(constraint.Height) ? constraint.Height : width / ratio,
            width / ratio);
        // Prefer whole layout units so child Uniform images and rounded clips share edges.
        width = Math.Round(width);
        height = Math.Round(height);
        var size = new Size(width, height);
        base.MeasureOverride(size);
        return size;
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        var size = new Size(Math.Round(finalSize.Width), Math.Round(finalSize.Height));
        return base.ArrangeOverride(size);
    }
}
