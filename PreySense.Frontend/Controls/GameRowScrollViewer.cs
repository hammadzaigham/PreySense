using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Controls;

public class GameRowScrollViewer : ScrollViewer
{
    private int _wheelDelta;
    private TranslateTransform? _rowTranslation;

    public override void OnApplyTemplate()
    {
        base.OnApplyTemplate();
        _rowTranslation = null;
        if (GetTemplateChild("PART_ScrollContentPresenter") is ScrollContentPresenter presenter &&
            presenter.Content is ItemsPresenter rows)
        {
            _rowTranslation = new TranslateTransform();
            rows.RenderTransform = _rowTranslation;
        }
    }

    protected override void OnScrollChanged(ScrollChangedEventArgs e)
    {
        base.OnScrollChanged(e);
        if (!ReferenceEquals(e.OriginalSource, this) || _rowTranslation is not { } translation)
            return;

        if (!Motion.IsAllowed(this) || e.ExtentHeightChange != 0 || e.ViewportHeightChange != 0)
        {
            translation.BeginAnimation(TranslateTransform.YProperty, null);
            return;
        }

        if (e.VerticalChange == 0)
            return;

        // The virtualizing panel may already have recycled the outgoing row.
        // Ease the new rows into place without translating a full row of empty space.
        double start = Math.Clamp(translation.Y + e.VerticalChange * 16, -24, 24);
        translation.BeginAnimation(TranslateTransform.YProperty,
            new DoubleAnimation(start, 0, Motion.Selection)
            {
                EasingFunction = Motion.EaseOut,
                FillBehavior = FillBehavior.Stop
            });
    }

    protected override void OnMouseWheel(MouseWheelEventArgs e)
    {
        if (e.Handled || ScrollableHeight <= 0)
            return;

        _wheelDelta += e.Delta;
        int rows = _wheelDelta / Mouse.MouseWheelDeltaForOneLine;
        _wheelDelta %= Mouse.MouseWheelDeltaForOneLine;
        if (rows != 0)
            ScrollToVerticalOffset(VerticalOffset - rows);

        e.Handled = true;
    }
}
