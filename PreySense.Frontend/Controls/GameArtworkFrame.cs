using System.Windows;
using System.Windows.Controls;

namespace PreySense.Frontend.Controls;

/// <summary>Reserves a Steam-header-sized slot (460:215) with device-pixel-aligned clipping.</summary>
public sealed class GameArtworkFrame : Border
{
    public const double AspectRatio = 460d / 215d;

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

        double width = constraint.Width;
        double height = Math.Min(
            double.IsFinite(constraint.Height) ? constraint.Height : width / AspectRatio,
            width / AspectRatio);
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
