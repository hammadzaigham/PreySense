using System.Globalization;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;

namespace PreySense.Frontend.Controls;

internal sealed record NativeFanPlotPoint(int Stage, int Temperature, int CpuRpm, int GpuRpm);

public sealed class NativeFanStageGraph : FrameworkElement
{
    private int _lowTemperature = 30;
    private int _highTemperature = 100;
    private const int Radius = 4;
    private IReadOnlyList<NativeFanPlotPoint> _stages = [];
    private IReadOnlyList<NativeFanPlotPoint> _factory = [];
    private (NativeFanPlotPoint Point, bool Gpu, Point Origin)? _drag;
    private int _selected = -1;
    private bool _dragged;
    private Brush CpuBrush => (Brush)FindResource("AccentBrush");
    private Brush GpuBrush => (Brush)FindResource("WarningTextBrush");
    private Rect Plot => new(46, 12, Math.Max(1, ActualWidth - 62), Math.Max(1, ActualHeight - 38));

    internal event Action<int>? StageSelected;
    internal event Action<int>? StageAdded;
    internal event Action<int>? StageRemoved;
    internal event Action<int, int, bool, int, int, int>? StageDragged;
    internal bool CanAdd { get; set; }
    internal int MaximumRpm { get; private set; } = 6800;

    public NativeFanStageGraph() => Focusable = true;

    internal void Update(IReadOnlyList<NativeFanPlotPoint> stages, IReadOnlyList<NativeFanPlotPoint> factory, int maximumRpm, int selected)
    {
        _stages = stages;
        _factory = factory;
        _lowTemperature = 30;
        _highTemperature = 100;
        foreach (var point in stages.Concat(factory))
        {
            if (point.Temperature < 0) continue;
            _lowTemperature = Math.Min(_lowTemperature, point.Temperature / 10 * 10);
            _highTemperature = Math.Max(_highTemperature, (point.Temperature + 9) / 10 * 10);
        }
        MaximumRpm = Math.Max(1, maximumRpm);
        _selected = selected;
        InvalidateVisual();
    }

    private Point Position(NativeFanPlotPoint point, bool gpu) =>
        new(Plot.Left + ((point.Temperature < 0 ? _lowTemperature : point.Temperature) - _lowTemperature) * Plot.Width / (_highTemperature - _lowTemperature),
            Plot.Bottom - (gpu ? point.GpuRpm : point.CpuRpm) * Plot.Height / MaximumRpm);

    protected override void OnRender(DrawingContext dc)
    {
        base.OnRender(dc);
        dc.DrawRectangle(Brushes.Transparent, null, new Rect(RenderSize));
        var plot = Plot;
        var label = (Brush)FindResource("TextSecondaryBrush");
        var grid = new Pen((Brush)FindResource("SeparatorBrush"), 1);
        void DrawLabel(string text, double x, double y, bool centered = false)
        {
            var formatted = new FormattedText(text, CultureInfo.CurrentUICulture, FlowDirection.LeftToRight,
                new Typeface("Segoe UI"), 11, label, VisualTreeHelper.GetDpi(this).PixelsPerDip);
            dc.DrawText(formatted, new Point(centered ? x - formatted.Width / 2 : x, y));
        }
        for (int i = 0; i <= 4; i++)
        {
            double y = plot.Bottom - plot.Height * i / 4;
            dc.DrawLine(grid, new Point(plot.Left, y), new Point(plot.Right, y));
            DrawLabel((MaximumRpm * i / 4).ToString("N0"), 0, y - 7);
        }
        for (int temp = _lowTemperature; temp <= _highTemperature; temp += 10)
        {
            double x = Position(new(0, temp, 0, 0), false).X;
            dc.DrawLine(grid, new Point(x, plot.Top), new Point(x, plot.Bottom));
            DrawLabel($"{temp}°", x, plot.Bottom + 6, centered: true);
        }

        dc.PushClip(new RectangleGeometry(new Rect(plot.X - Radius, plot.Y - Radius, plot.Width + Radius * 2, plot.Height + Radius * 2)));
        DrawCurve(_factory, CpuBrush, false, true);
        DrawCurve(_factory, GpuBrush, true, true);
        DrawCurve(_stages, CpuBrush, false, false);
        DrawCurve(_stages, GpuBrush, true, false);
        foreach (var point in _stages)
        {
            if (point.Stage < 0 || point.Temperature > _highTemperature) continue;
            int radius = point.Stage == _selected ? Radius + 1 : Radius;
            dc.DrawEllipse(CpuBrush, null, Position(point, false), radius, radius);
            dc.DrawRectangle(GpuBrush, null, new Rect(Position(point, true) - new Vector(radius - 1, radius - 1),
                new Size((radius - 1) * 2, (radius - 1) * 2)));
        }
        dc.Pop();

        void DrawCurve(IReadOnlyList<NativeFanPlotPoint> points, Brush brush, bool gpu, bool factory)
        {
            if (points.Count == 0) return;
            var pen = new Pen(brush, factory ? (gpu ? 3 : 4) : (gpu ? 1.5 : 2.5));
            if (factory)
            {
                pen.DashCap = PenLineCap.Flat;
                pen.DashStyle = new DashStyle(gpu ? [1.2, 2.4] : [2.4, 1.2], gpu ? 1.8 : 0);
                dc.PushOpacity(.55);
            }
            var previous = Position(points[0], gpu);
            foreach (var point in points.Skip(1))
            {
                var current = Position(point, gpu);
                var corner = new Point(current.X, previous.Y);
                dc.DrawLine(pen, previous, corner);
                dc.DrawLine(pen, corner, current);
                previous = current;
            }
            dc.DrawLine(pen, previous, new Point(plot.Right, previous.Y));
            if (factory) dc.Pop();
        }
    }

    protected override void OnMouseLeftButtonDown(MouseButtonEventArgs e)
    {
        base.OnMouseLeftButtonDown(e);
        var mouse = e.GetPosition(this);
        var hit = (from point in _stages
                   where point.Stage >= 0 && point.Temperature <= _highTemperature
                   from gpu in new[] { false, true }
                   let distance = (Position(point, gpu) - mouse).LengthSquared
                   where distance <= 100
                   orderby distance, gpu && point.CpuRpm == point.GpuRpm && !Keyboard.Modifiers.HasFlag(ModifierKeys.Shift)
                   select (Point: point, Gpu: gpu)).FirstOrDefault();
        if (hit.Point is not null)
        {
            Focus();
            StageSelected?.Invoke(hit.Point.Stage);
            _drag = (hit.Point, hit.Gpu || Keyboard.Modifiers.HasFlag(ModifierKeys.Shift), mouse);
            _dragged = false;
            CaptureMouse();
            e.Handled = true;
        }
        else if (CanAdd && e.ClickCount == 2 && Plot.Contains(mouse))
        {
            Focus();
            StageAdded?.Invoke(MouseTemperature(mouse.X));
            e.Handled = true;
        }
    }

    private int MouseTemperature(double x) => Math.Clamp(
        (int)Math.Round(_lowTemperature + (x - Plot.Left) * (_highTemperature - _lowTemperature) / Plot.Width),
        _lowTemperature, _highTemperature);

    protected override void OnMouseMove(MouseEventArgs e)
    {
        base.OnMouseMove(e);
        if (_drag is not { } drag || !IsMouseCaptured || !e.LeftButton.Equals(MouseButtonState.Pressed)) return;
        var current = e.GetPosition(this);
        var delta = current - drag.Origin;
        if (!_dragged && Math.Abs(delta.X) < SystemParameters.MinimumHorizontalDragDistance
            && Math.Abs(delta.Y) < SystemParameters.MinimumVerticalDragDistance) return;
        _dragged = true;
        int temperature = drag.Point.Temperature + (int)Math.Round(delta.X * (_highTemperature - _lowTemperature) / Plot.Width);
        int rpmDelta = (int)Math.Round(-delta.Y * MaximumRpm / Plot.Height);
        StageDragged?.Invoke(drag.Point.Stage, temperature, drag.Gpu, drag.Point.CpuRpm, drag.Point.GpuRpm, rpmDelta);
    }

    protected override void OnMouseLeftButtonUp(MouseButtonEventArgs e)
    {
        base.OnMouseLeftButtonUp(e);
        if (!IsMouseCaptured) return;
        ReleaseMouseCapture();
        e.Handled = true;
    }

    protected override void OnLostMouseCapture(MouseEventArgs e)
    {
        _drag = null;
        base.OnLostMouseCapture(e);
    }

    protected override void OnKeyDown(KeyEventArgs e)
    {
        base.OnKeyDown(e);
        var editable = _stages.Where(p => p.Stage >= 0).ToArray();
        if (editable.Length == 0 && e.Key != Key.Insert) return;
        int index = Array.FindIndex(editable, p => p.Stage == _selected);
        if (e.Key == Key.Insert && CanAdd)
        {
            int temperature = editable.Length < 2 ? 60 : index < 0 || index == editable.Length - 1
                ? (editable[0].Temperature + editable[1].Temperature) / 2
                : (editable[index].Temperature + editable[index + 1].Temperature) / 2;
            StageAdded?.Invoke(temperature);
        }
        else if (e.Key == Key.Delete && index >= 0)
            StageRemoved?.Invoke(_selected);
        else if (e.Key is Key.Left or Key.Right)
            StageSelected?.Invoke(editable[Math.Clamp(index + (e.Key == Key.Left ? -1 : 1), 0, editable.Length - 1)].Stage);
        else if (e.Key is Key.Up or Key.Down && index >= 0)
        {
            var point = editable[index];
            StageDragged?.Invoke(point.Stage, point.Temperature, Keyboard.Modifiers.HasFlag(ModifierKeys.Shift),
                point.CpuRpm, point.GpuRpm, e.Key == Key.Up ? 50 : -50);
        }
        else return;
        e.Handled = true;
    }
}
