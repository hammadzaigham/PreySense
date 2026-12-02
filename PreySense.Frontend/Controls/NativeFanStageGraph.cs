using System.Globalization;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;

namespace PreySense.Frontend.Controls;

internal sealed record NativeFanPlotPoint(int Stage, int Temperature, int CpuRpm, int GpuRpm, int? GpuTemperature = null)
{
    internal int CpuTemperature => Temperature;
    internal int EffectiveGpuTemperature => GpuTemperature ?? Temperature;
    internal int TemperatureFor(bool gpu) => gpu ? EffectiveGpuTemperature : Temperature;
}

public sealed class NativeFanStageGraph : FrameworkElement
{
    private int _lowTemperature = 30;
    private int _highTemperature = 110;
    private const int Radius = 4;
    private IReadOnlyList<NativeFanPlotPoint> _stages = [];
    private IReadOnlyList<NativeFanPlotPoint> _factory = [];
    private (NativeFanPlotPoint Point, bool Gpu, Point Origin)? _drag;
    private int _selected = -1;
    private int _hoverStage = -1;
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
        _highTemperature = 110;
        foreach (var point in stages.Concat(factory))
        {
            ExpandTemperatureBounds(point.CpuTemperature);
            ExpandTemperatureBounds(point.EffectiveGpuTemperature);
        }
        int maxRpm = Math.Max(1, maximumRpm);
        foreach (var point in stages.Concat(factory))
            maxRpm = Math.Max(maxRpm, Math.Max(point.CpuRpm, point.GpuRpm));
        MaximumRpm = maxRpm;
        _selected = selected;
        InvalidateVisual();
    }

    private void ExpandTemperatureBounds(int temperature)
    {
        if (temperature < 0) return;
        _lowTemperature = Math.Min(_lowTemperature, temperature / 10 * 10);
        _highTemperature = Math.Max(_highTemperature, (temperature + 9) / 10 * 10);
    }

    private bool IsPlottable(NativeFanPlotPoint point, bool gpu)
    {
        int temp = point.TemperatureFor(gpu);
        return temp >= 0 && temp <= _highTemperature;
    }

    internal Point Position(NativeFanPlotPoint point, bool gpu)
    {
        int temp = point.TemperatureFor(gpu);
        return new(Plot.Left + ((temp < 0 ? _lowTemperature : temp) - _lowTemperature) * Plot.Width / (_highTemperature - _lowTemperature),
            Plot.Bottom - (gpu ? point.GpuRpm : point.CpuRpm) * Plot.Height / MaximumRpm);
    }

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
                new Typeface("Segoe UI"), 10.5, label, VisualTreeHelper.GetDpi(this).PixelsPerDip);
            dc.DrawText(formatted, new Point(centered ? x - formatted.Width / 2 : x, y));
        }
        for (int i = 0; i <= 10; i++)
        {
            double y = plot.Bottom - plot.Height * i / 10;
            int rpm = (int)Math.Round(MaximumRpm * (i / 10.0) / 50.0) * 50;
            if (i == 0) rpm = 0;
            if (i == 10) rpm = MaximumRpm;
            dc.DrawLine(grid, new Point(plot.Left, y), new Point(plot.Right, y));
            var formatted = new FormattedText(rpm.ToString("N0", CultureInfo.CurrentUICulture), CultureInfo.CurrentUICulture,
                FlowDirection.LeftToRight, new Typeface("Segoe UI"), 10.5, label, VisualTreeHelper.GetDpi(this).PixelsPerDip);
            dc.DrawText(formatted, new Point(Math.Max(0, plot.Left - formatted.Width - 6), y - formatted.Height / 2));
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
            if (point.Stage < 0) continue;
            bool isSelected = point.Stage == _selected;
            bool isHovered = point.Stage == _hoverStage;
            int radius = isSelected ? Radius + 1 : Radius;
            if (IsPlottable(point, false))
            {
                var cpuPos = Position(point, false);
                if (isSelected || isHovered)
                    dc.DrawEllipse(null, new Pen(CpuBrush, isSelected ? 1.5 : 1), cpuPos, radius + 2.5, radius + 2.5);
                dc.DrawEllipse(CpuBrush, null, cpuPos, radius, radius);
            }
            if (IsPlottable(point, true))
            {
                var gpuPos = Position(point, true);
                if (isSelected || isHovered)
                    dc.DrawRectangle(null, new Pen(GpuBrush, isSelected ? 1.5 : 1),
                        new Rect(gpuPos - new Vector(radius + 1.5, radius + 1.5), new Size((radius + 1.5) * 2, (radius + 1.5) * 2)));
                dc.DrawRectangle(GpuBrush, null, new Rect(gpuPos - new Vector(radius - 1, radius - 1),
                    new Size((radius - 1) * 2, (radius - 1) * 2)));
            }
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
                if (!IsPlottable(point, gpu)) continue;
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

    internal bool BeginDragAt(Point mouse, bool shiftPressed)
    {
        var hit = (from point in _stages
                   where point.Stage >= 0
                   from gpu in new[] { false, true }
                   where IsPlottable(point, gpu)
                   let distance = (Position(point, gpu) - mouse).LengthSquared
                   where distance <= 100
                   orderby distance, gpu && point.CpuRpm == point.GpuRpm && point.CpuTemperature == point.EffectiveGpuTemperature && !shiftPressed
                   select (Point: point, Gpu: gpu)).FirstOrDefault();
        if (hit.Point is null) return false;
        StageSelected?.Invoke(hit.Point.Stage);
        _drag = (hit.Point, hit.Gpu || shiftPressed, mouse);
        _dragged = false;
        return true;
    }

    internal bool MoveDragTo(Point current)
    {
        if (_drag is not { } drag) return false;
        var delta = current - drag.Origin;
        if (!_dragged && Math.Abs(delta.X) < SystemParameters.MinimumHorizontalDragDistance
            && Math.Abs(delta.Y) < SystemParameters.MinimumVerticalDragDistance) return false;
        _dragged = true;
        int temperature = drag.Point.TemperatureFor(drag.Gpu) + (int)Math.Round(delta.X * (_highTemperature - _lowTemperature) / Plot.Width);
        int rpmDelta = (int)Math.Round(-delta.Y * MaximumRpm / Plot.Height);
        StageDragged?.Invoke(drag.Point.Stage, temperature, drag.Gpu, drag.Point.CpuRpm, drag.Point.GpuRpm, rpmDelta);
        return true;
    }

    internal void EndDrag() => _drag = null;

    protected override void OnMouseLeftButtonDown(MouseButtonEventArgs e)
    {
        base.OnMouseLeftButtonDown(e);
        var mouse = e.GetPosition(this);
        if (BeginDragAt(mouse, Keyboard.Modifiers.HasFlag(ModifierKeys.Shift)))
        {
            Focus();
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
        if (_drag is null || !IsMouseCaptured || !e.LeftButton.Equals(MouseButtonState.Pressed))
        {
            var mouse = e.GetPosition(this);
            var hover = (from point in _stages
                         where point.Stage >= 0
                         from gpu in new[] { false, true }
                         where IsPlottable(point, gpu)
                         let distance = (Position(point, gpu) - mouse).LengthSquared
                         where distance <= 120
                         orderby distance
                         select point.Stage).FirstOrDefault(-1);
            Cursor = hover >= 0 ? Cursors.SizeAll : Cursors.Arrow;
            if (hover != _hoverStage)
            {
                _hoverStage = hover;
                InvalidateVisual();
            }
            return;
        }
        MoveDragTo(e.GetPosition(this));
    }

    protected override void OnMouseLeftButtonUp(MouseButtonEventArgs e)
    {
        base.OnMouseLeftButtonUp(e);
        if (!IsMouseCaptured) return;
        ReleaseMouseCapture();
        e.Handled = true;
    }

    protected override void OnMouseLeave(MouseEventArgs e)
    {
        base.OnMouseLeave(e);
        if (_hoverStage != -1)
        {
            _hoverStage = -1;
            InvalidateVisual();
        }
    }

    protected override void OnLostMouseCapture(MouseEventArgs e)
    {
        EndDrag();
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
            bool gpu = Keyboard.Modifiers.HasFlag(ModifierKeys.Shift);
            int temperature = editable.Length < 2 ? 60 : index < 0 || index == editable.Length - 1
                ? (editable[0].TemperatureFor(gpu) + editable[1].TemperatureFor(gpu)) / 2
                : (editable[index].TemperatureFor(gpu) + editable[index + 1].TemperatureFor(gpu)) / 2;
            StageAdded?.Invoke(temperature);
        }
        else if (e.Key == Key.Delete && index >= 0)
            StageRemoved?.Invoke(_selected);
        else if (e.Key is Key.Left or Key.Right)
            StageSelected?.Invoke(editable[Math.Clamp(index + (e.Key == Key.Left ? -1 : 1), 0, editable.Length - 1)].Stage);
        else if (e.Key is Key.Up or Key.Down && index >= 0)
        {
            var point = editable[index];
            bool gpu = Keyboard.Modifiers.HasFlag(ModifierKeys.Shift);
            StageDragged?.Invoke(point.Stage, point.TemperatureFor(gpu), gpu,
                point.CpuRpm, point.GpuRpm, e.Key == Key.Up ? 50 : -50);
        }
        else return;
        e.Handled = true;
    }
}
