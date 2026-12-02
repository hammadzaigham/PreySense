using System.Windows;
using System.Windows.Controls;

namespace PreySense.Frontend.Views;

public sealed class LauncherRowViewport : Grid
{
    // Includes the existing hover insets and ends in the gap between portrait rows.
    private const double TwoRowHeight = 512;
    private const double OneRowHeight = TwoRowHeight - (165 * 1.5 + 12);
    private int _rowCount;

    internal void SetRowCount(int count)
    {
        if (_rowCount == count) return;
        _rowCount = count;
        InvalidateMeasure();
    }

    protected override Size MeasureOverride(Size availableSize)
    {
        if (_rowCount == 0)
            return base.MeasureOverride(availableSize);

        double height = _rowCount > 1 && availableSize.Height >= TwoRowHeight
            ? TwoRowHeight
            : Math.Min(availableSize.Height, OneRowHeight);
        return base.MeasureOverride(new Size(availableSize.Width, height));
    }
}
