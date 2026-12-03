using System.Windows.Controls;
using System.Windows.Input;

namespace PreySense.Frontend.Controls;

public class GameRowScrollViewer : ScrollViewer
{
    private int _wheelDelta;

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
