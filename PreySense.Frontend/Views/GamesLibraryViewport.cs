using System.Windows;
using System.Windows.Controls;

namespace PreySense.Frontend.Views;

/// <summary>
/// Constrains the Games library grid to a whole number of portrait rows
/// (prefer 3) so a partial next row never peeks into the viewport.
/// Uses 165×248 DIP covers, 12 DIP row gaps, and matched 6 DIP top/bottom pads.
/// </summary>
public sealed class GamesLibraryViewport : Grid
{
    internal const double CoverSlotWidth = 165;
    /// <summary>Exact 2:3 height for a 165 DIP-wide <c>PortraitGameCard</c>.</summary>
    internal const double CoverSlotHeight = CoverSlotWidth * 1.5; // 247.5
    internal const double RowGap = 12;
    internal const double VerticalPad = 6;
    internal const int PreferredVisibleRows = 3;

    /// <summary>Legacy alias used by window chrome sizing.</summary>
    internal const double OneRowHeight = VerticalPad * 2 + CoverSlotHeight;

    internal static double ViewportHeightForRows(int rows)
    {
        if (rows <= 0) return 0;
        // Matched pads + covers + per-row bottom Margin="0,0,0,12" (including trailing gap).
        return VerticalPad * 2 + rows * (CoverSlotHeight + RowGap);
    }

    internal static int FitVisibleRows(double availableHeight, int preferred = PreferredVisibleRows)
    {
        int rows = Math.Clamp(preferred, 1, PreferredVisibleRows);
        while (rows > 1 && ViewportHeightForRows(rows) > availableHeight + 0.5)
            rows--;
        return rows;
    }

    protected override Size MeasureOverride(Size availableSize)
    {
        double target = ResolveHeight(availableSize.Height);
        var measured = base.MeasureOverride(new Size(availableSize.Width, target));
        return new Size(measured.Width, target);
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        double target = ResolveHeight(finalSize.Height);
        base.ArrangeOverride(new Size(finalSize.Width, target));
        return new Size(finalSize.Width, target);
    }

    private double ResolveHeight(double availableHeight)
    {
        double preferred = ViewportHeightForRows(PreferredVisibleRows);
        double cap = preferred;
        if (MaxHeight is > 0 and not double.PositiveInfinity)
            cap = Math.Min(cap, MaxHeight);
        if (!(double.IsInfinity(availableHeight) || double.IsNaN(availableHeight)))
            cap = Math.Min(cap, availableHeight);
        return ViewportHeightForRows(FitVisibleRows(cap));
    }
}
