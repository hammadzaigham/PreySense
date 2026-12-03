using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Controls;

public class GameRowScrollViewer : ScrollViewer
{
    private static readonly Duration RowScrollDuration = TimeSpan.FromMilliseconds(220);
    private int _wheelDelta;
    private double? _requestedRow;
    private TranslateTransform? _rowTranslation;

    public GameRowScrollViewer()
    {
        AddHandler(ScrollBar.ScrollEvent, new ScrollEventHandler(OnScrollbarScroll), handledEventsToo: true);
    }

    private void OnScrollbarScroll(object sender, ScrollEventArgs e)
    {
        if (ReferenceEquals(e.OriginalSource, GetTemplateChild("PART_VerticalScrollBar")))
        {
            double row = Math.Floor(e.NewValue);
            _requestedRow = row != VerticalOffset ? row : null;
        }
    }

    public override void OnApplyTemplate()
    {
        base.OnApplyTemplate();
        _rowTranslation = null;
        _requestedRow = null;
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
            _requestedRow = null;
            translation.BeginAnimation(TranslateTransform.YProperty, null);
            return;
        }

        if (e.VerticalChange == 0)
            return;

        bool userScroll = _requestedRow == e.VerticalOffset;
        _requestedRow = null;
        if (!userScroll)
        {
            translation.BeginAnimation(TranslateTransform.YProperty, null);
            return;
        }

        // The virtualizing panel may already have recycled the outgoing row.
        // Ease the new rows into place without translating a full row of empty space.
        double start = Math.Clamp(translation.Y + e.VerticalChange * 22, -32, 32);
        translation.BeginAnimation(TranslateTransform.YProperty,
            new DoubleAnimation(start, 0, RowScrollDuration)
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
        double target = Math.Clamp(VerticalOffset - rows, 0, ScrollableHeight);
        if (target != VerticalOffset)
        {
            _requestedRow = target;
            ScrollToVerticalOffset(target);
        }

        e.Handled = true;
    }
}
