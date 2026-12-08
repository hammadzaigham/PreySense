using System.Windows;
using System.Windows.Controls;

namespace PreySense.Frontend.Views;

/// <summary>
/// Constrains the Games library grid to a whole number of portrait rows
/// (prefer 3). Each logical item includes the gap after its covers so the last
/// visible item fits in full without showing any part of the next row.
/// </summary>
public sealed class GamesLibraryViewport : Grid
{
    internal const double CoverSlotWidth = 165;
    internal const double CoverSlotHeight = CoverSlotWidth * 1.5; // 247.5
    internal const double RowGap = 12;
    internal const double OneRowHeight = CoverSlotHeight + RowGap;
    internal const int PreferredVisibleRows = 3;

    public static readonly DependencyProperty RowHeightProperty = DependencyProperty.Register(
        nameof(RowHeight), typeof(double), typeof(GamesLibraryViewport), new FrameworkPropertyMetadata(OneRowHeight));

    public double RowHeight
    {
        get => (double)GetValue(RowHeightProperty);
        set => SetValue(RowHeightProperty, value);
    }

    internal static double RowHeightForDpi(double scale) =>
        Math.Ceiling(OneRowHeight * scale) / scale;

    // Reserve the full reveal's remaining height so the same number of rows
    // fits before, during, and after the toolbar's animation.
    internal static int FitStableRows(double availableHeight, double currentSettingsHeight,
        double expandedSettingsHeight, double rowHeight) =>
        FitVisibleRows(availableHeight - Math.Max(0, expandedSettingsHeight - currentSettingsHeight), rowHeight);

    internal static int FitVisibleRows(double availableHeight, double rowHeight) =>
        Math.Clamp((int)Math.Floor((availableHeight + 0.0001) / rowHeight), 0, PreferredVisibleRows);
}
