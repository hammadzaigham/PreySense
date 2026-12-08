using System.Globalization;
using PreySense.Core.Services;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;

namespace PreySense.Frontend.Controls;

internal sealed record NativeFanPlotPoint(int Stage, int Temperature, int CpuRpm, int GpuRpm, int? GpuTemperature = null)
{
    internal int CpuTemperature => Temperature;
    internal int EffectiveGpuTemperature => GpuTemperature ?? Temperature;
    internal int TemperatureFor(bool gpu) => gpu ? EffectiveGpuTemperature : Temperature;
    internal bool IsLeadIn => Stage == 0 && Temperature < 0;
}

public sealed class NativeFanStageGraph : FrameworkElement
{
    private const int LowTemperature = WpfFanCurveControl.MinCelsius;
    private const int HighTemperature = WpfFanCurveControl.MaxCelsius;
    private const int Radius = 4;
    private static readonly Typeface CachedTypeface = new("Segoe UI");
    private Pen? _cachedGridPen;
    private Brush? _cachedGridBrush;
    private Pen? _cachedActivePen;
    private Brush? _cachedActiveBrush;
    private Pen? _cachedSelectPen;
    private Pen? _cachedHoverPen;
    private Brush? _cachedAccentBrush;
    private Pen? _cachedCurvePen;
    private Pen? _cachedFactoryPen;
    private Brush? _cachedFactoryBrush;
    private IReadOnlyList<NativeFanPlotPoint> _stages = [];
    private IReadOnlyList<NativeFanPlotPoint> _factory = [];
    private (NativeFanPlotPoint Point, bool Gpu, Point Origin)? _drag;
    private Point _lastDragPosition;
    internal bool? GridSnapOverride { get; set; }
    private bool IsGridSnapActive => GridSnapOverride ?? (Keyboard.Modifiers & ModifierKeys.Shift) != 0;
    private int _selected = -1;
    private int? _activeStage;
    private int _hoverStage = -1;
    private bool _dragged;
    private static readonly DependencyProperty AccentBrushProperty = DependencyProperty.Register(
        "AccentBrush", typeof(Brush), typeof(NativeFanStageGraph),
        new FrameworkPropertyMetadata(Brushes.SkyBlue, FrameworkPropertyMetadataOptions.AffectsRender));
    private Brush CpuBrush => (Brush)GetValue(AccentBrushProperty);
    internal bool IsGpu { get; set; }
    private Rect Plot => new(46, 12, Math.Max(1, ActualWidth - 62), Math.Max(1, ActualHeight - 38));

    internal event Action<int>? StageSelected;
    internal event Action<int>? StageAdded;
    internal event Action<int>? StageRemoved;
    internal event Action<int, int, bool, int, int, int>? StageDragged;
    internal bool CanAdd { get; set; }
    internal bool CanRemove { get; set; } = true;
    internal int MaximumRpm { get; private set; } = 6800;

    public NativeFanStageGraph()
    {
        Focusable = true;
        SetResourceReference(AccentBrushProperty, "AccentBrush");
    }

    internal void SetActiveStage(int? stage)
    {
        if (_activeStage == stage) return;
        _activeStage = stage;
        InvalidateVisual();
    }

    internal void Update(IReadOnlyList<NativeFanPlotPoint> stages, IReadOnlyList<NativeFanPlotPoint> factory, int maximumRpm, int selected)
    {
        _stages = stages;
        _factory = factory;
        int maxRpm = Math.Max(1, maximumRpm);
        foreach (var point in stages.Concat(factory))
            maxRpm = Math.Max(maxRpm, IsGpu ? point.GpuRpm : point.CpuRpm);
        MaximumRpm = maxRpm;
        _selected = selected;
        InvalidateVisual();
    }

    private bool IsPlottable(NativeFanPlotPoint point, bool gpu)
    {
        if (point.IsLeadIn) return true;
        int temp = point.TemperatureFor(gpu);
        return temp >= 0 && temp <= HighTemperature;
    }

    internal Point Position(NativeFanPlotPoint point, bool gpu)
    {
        if (point.IsLeadIn)
            return new(Plot.Left, Plot.Bottom - (gpu ? point.GpuRpm : point.CpuRpm) * Plot.Height / MaximumRpm);
        int temp = point.TemperatureFor(gpu);
        return new(Plot.Left + ((temp < 0 ? LowTemperature : temp) - LowTemperature) * Plot.Width / (HighTemperature - LowTemperature),
            Plot.Bottom - (gpu ? point.GpuRpm : point.CpuRpm) * Plot.Height / MaximumRpm);
    }

    internal Point HandlePosition(NativeFanPlotPoint point, bool gpu)
    {
        var position = Position(point, gpu);
        if (!point.IsLeadIn && (point.Stage != 1 || point.TemperatureFor(gpu) != LowTemperature))
            return position;

        var other = _stages.FirstOrDefault(candidate => point.IsLeadIn
            ? candidate.Stage == 1 && candidate.TemperatureFor(gpu) == LowTemperature
            : candidate.IsLeadIn);
        if (other is not null && position == Position(other, gpu))
        {
            // Keep the curve at its actual coordinate and separate only the two handles.
            position.X += point.IsLeadIn ? -5 : 5;
        }
        return position;
    }

    protected override void OnRender(DrawingContext dc)
    {
        base.OnRender(dc);
        dc.DrawRectangle(Brushes.Transparent, null, new Rect(RenderSize));
        var plot = Plot;
        double pixelsPerDip = VisualTreeHelper.GetDpi(this).PixelsPerDip;
        var label = (Brush)FindResource("TextSecondaryBrush");
        var separator = (Brush)FindResource("SeparatorBrush");
        var textPrimary = (Brush)FindResource("TextPrimaryBrush");
        var accent = CpuBrush;
        if (!ReferenceEquals(separator, _cachedGridBrush) || _cachedGridPen is null)
        {
            _cachedGridBrush = separator;
            _cachedGridPen = new Pen(separator, 1);
            if (_cachedGridPen.CanFreeze) _cachedGridPen.Freeze();
        }
        if (!ReferenceEquals(textPrimary, _cachedActiveBrush) || _cachedActivePen is null)
        {
            _cachedActiveBrush = textPrimary;
            _cachedActivePen = new Pen(textPrimary, 1);
            if (_cachedActivePen.CanFreeze) _cachedActivePen.Freeze();
        }
        if (!ReferenceEquals(accent, _cachedAccentBrush) || _cachedSelectPen is null)
        {
            _cachedAccentBrush = accent;
            _cachedSelectPen = new Pen(accent, 1.5);
            _cachedHoverPen = new Pen(accent, 1);
            _cachedCurvePen = new Pen(accent, 2.5) { LineJoin = PenLineJoin.Round };
            if (_cachedSelectPen.CanFreeze) _cachedSelectPen.Freeze();
            if (_cachedHoverPen.CanFreeze) _cachedHoverPen.Freeze();
            if (_cachedCurvePen.CanFreeze) _cachedCurvePen.Freeze();
        }
        if (!ReferenceEquals(label, _cachedFactoryBrush) || _cachedFactoryPen is null)
        {
            _cachedFactoryBrush = label;
            _cachedFactoryPen = new Pen(label, 1.5)
            {
                LineJoin = PenLineJoin.Round,
                DashCap = PenLineCap.Flat,
                DashStyle = DashStyles.Dash
            };
            if (_cachedFactoryPen.CanFreeze) _cachedFactoryPen.Freeze();
        }
        var grid = _cachedGridPen;
        void DrawLabel(string text, double x, double y, bool centered = false)
        {
            var formatted = new FormattedText(text, CultureInfo.CurrentUICulture, FlowDirection.LeftToRight,
                CachedTypeface, 10.5, label, pixelsPerDip);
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
                FlowDirection.LeftToRight, CachedTypeface, 10.5, label, pixelsPerDip);
            dc.DrawText(formatted, new Point(Math.Max(0, plot.Left - formatted.Width - 6), y - formatted.Height / 2));
        }
        for (int temp = LowTemperature; temp <= HighTemperature; temp += 10)
        {
            double x = Position(new(0, temp, 0, 0), false).X;
            dc.DrawLine(grid, new Point(x, plot.Top), new Point(x, plot.Bottom));
            DrawLabel(TemperatureDisplay.Current.Format(temp), x, plot.Bottom + 6, centered: true);
        }

        int clipPad = Radius + 10;
        dc.PushClip(new RectangleGeometry(new Rect(plot.X - clipPad, plot.Y - clipPad, plot.Width + clipPad * 2, plot.Height + clipPad * 2)));
        DrawCurve(_factory, IsGpu, true);
        DrawCurve(_stages, IsGpu, false);
        foreach (var point in _stages)
        {
            if (point.Stage < 0 || !IsPlottable(point, IsGpu)) continue;
            var position = HandlePosition(point, IsGpu);
            bool selected = point.Stage == _selected;
            if (point.IsLeadIn)
            {
                double r = selected ? Radius + 1.5 : Radius + 0.5;
                if (point.Stage == _activeStage)
                    dc.DrawEllipse(null, _cachedActivePen, position, r + 4.5, r + 4.5);
                if (selected || point.Stage == _hoverStage)
                    dc.DrawEllipse(null, selected ? _cachedSelectPen : _cachedHoverPen, position, r + 2.5, r + 2.5);
                var diamond = new StreamGeometry();
                using (var ctx = diamond.Open())
                {
                    ctx.BeginFigure(new Point(position.X, position.Y - r), isFilled: true, isClosed: true);
                    ctx.LineTo(new Point(position.X + r, position.Y), isStroked: false, isSmoothJoin: false);
                    ctx.LineTo(new Point(position.X, position.Y + r), isStroked: false, isSmoothJoin: false);
                    ctx.LineTo(new Point(position.X - r, position.Y), isStroked: false, isSmoothJoin: false);
                }
                diamond.Freeze();
                dc.DrawGeometry(accent, null, diamond);
            }
            else
            {
                if (point.Stage == _activeStage)
                    dc.DrawEllipse(null, _cachedActivePen, position, Radius + 5, Radius + 5);
                int radius = selected ? Radius + 1 : Radius;
                if (selected || point.Stage == _hoverStage)
                    dc.DrawEllipse(null, selected ? _cachedSelectPen : _cachedHoverPen, position, radius + 2.5, radius + 2.5);
                dc.DrawEllipse(accent, null, position, radius, radius);
            }
        }
        dc.Pop();

        var selectedPoint = _stages.FirstOrDefault(point => point.Stage == _selected && IsPlottable(point, IsGpu));
        if (selectedPoint is not null)
        {
            int rpm = IsGpu ? selectedPoint.GpuRpm : selectedPoint.CpuRpm;
            string readout = FormatPointReadout(selectedPoint, IsGpu, rpm);
            WpfFanCurveControl.DrawPointReadout(dc, plot, HandlePosition(selectedPoint, IsGpu),
                readout, grid,
                pixelsPerDip,
                textPrimary, (Brush)FindResource("ElevatedCardBgBrush"));
        }

        void DrawCurve(IReadOnlyList<NativeFanPlotPoint> points, bool gpu, bool factory)
        {
            if (points.Count == 0) return;
            var pen = factory ? _cachedFactoryPen! : _cachedCurvePen!;
            if (factory)
            {
                dc.PushOpacity(.55);
            }
            var previous = Position(points[0], gpu);
            var geometry = new StreamGeometry();
            using (var path = geometry.Open())
            {
                path.BeginFigure(previous, isFilled: false, isClosed: false);
                foreach (var point in points.Skip(1))
                {
                    if (!IsPlottable(point, gpu)) continue;
                    var current = Position(point, gpu);
                    var corner = new Point(current.X, previous.Y);
                    if (factory)
                    {
                        dc.DrawLine(pen, previous, corner);
                        dc.DrawLine(pen, corner, current);
                    }
                    else
                    {
                        path.LineTo(corner, true, false);
                        path.LineTo(current, true, false);
                    }
                    previous = current;
                }
                var end = new Point(plot.Right, previous.Y);
                if (factory) dc.DrawLine(pen, previous, end);
                else path.LineTo(end, true, false);
            }
            if (factory) dc.Pop();
            else
            {
                geometry.Freeze();
                dc.DrawGeometry(null, pen, geometry);
            }
        }
    }

    internal int[] GetVisibleRpmGridTicks() => WpfFanCurveControl.ComputeRpmGridTicks(MaximumRpm);

    internal int[] GetVisibleTemperatureGridTicks()
    {
        int step = WpfFanCurveControl.TemperatureGridStepCelsius;
        int count = (HighTemperature - LowTemperature) / step + 1;
        var ticks = new int[count];
        for (int i = 0; i < count; i++)
            ticks[i] = LowTemperature + i * step;
        return ticks;
    }

    internal bool BeginDragAt(Point mouse)
    {
        var hit = (from point in _stages
                   where point.Stage >= 0
                   let gpu = IsGpu
                   where IsPlottable(point, gpu)
                   let distance = (HandlePosition(point, gpu) - mouse).LengthSquared
                   where distance <= 100
                   orderby distance, point.Stage != _selected
                   select (Point: point, Gpu: gpu)).FirstOrDefault();
        if (hit.Point is null) return false;
        StageSelected?.Invoke(hit.Point.Stage);
        _drag = (hit.Point, hit.Gpu, mouse);
        _lastDragPosition = mouse;
        _dragged = false;
        return true;
    }

    internal static string FormatPointReadout(NativeFanPlotPoint point, bool gpu, int rpm) =>
        // Stage 0 is a visual 0°C RPM handle only; use the same readout style as normal points.
        point.IsLeadIn
            ? $"{TemperatureDisplay.Current.Format(WpfFanCurveControl.MinCelsius)} · {rpm:N0} RPM"
            : $"{TemperatureDisplay.Current.Format(point.TemperatureFor(gpu))} · {rpm:N0} RPM";

    internal bool MoveDragTo(Point current, bool? snapOverride = null)
    {
        if (_drag is not { } drag) return false;
        _lastDragPosition = current;
        var delta = current - drag.Origin;
        bool snap = snapOverride ?? IsGridSnapActive;
        int baseRpm = drag.Gpu ? drag.Point.GpuRpm : drag.Point.CpuRpm;

        if (drag.Point.IsLeadIn)
        {
            if (!_dragged && Math.Abs(delta.Y) < SystemParameters.MinimumVerticalDragDistance) return false;
            _dragged = true;
            int leadInRpmDelta = (int)Math.Round(-delta.Y * MaximumRpm / Plot.Height);
            if (snap)
            {
                int snappedRpm = WpfFanCurveControl.SnapToNearestTick(
                    Math.Clamp(baseRpm + leadInRpmDelta, 0, MaximumRpm),
                    GetVisibleRpmGridTicks());
                leadInRpmDelta = snappedRpm - baseRpm;
            }
            StageDragged?.Invoke(drag.Point.Stage, -1, drag.Gpu, drag.Point.CpuRpm, drag.Point.GpuRpm, leadInRpmDelta);
            return true;
        }
        if (!_dragged && Math.Abs(delta.X) < SystemParameters.MinimumHorizontalDragDistance
            && Math.Abs(delta.Y) < SystemParameters.MinimumVerticalDragDistance) return false;
        _dragged = true;
        const int dragSpan = HighTemperature - LowTemperature;
        int temperature = Math.Clamp(drag.Point.TemperatureFor(drag.Gpu)
            + (int)Math.Round(delta.X * dragSpan / Plot.Width), LowTemperature, HighTemperature);
        int rpmDelta = (int)Math.Round(-delta.Y * MaximumRpm / Plot.Height);
        if (snap)
        {
            temperature = Math.Clamp(WpfFanCurveControl.SnapTemperatureToGrid(temperature), LowTemperature, HighTemperature);
            int snappedRpm = WpfFanCurveControl.SnapToNearestTick(
                Math.Clamp(baseRpm + rpmDelta, 0, MaximumRpm),
                GetVisibleRpmGridTicks());
            rpmDelta = snappedRpm - baseRpm;
        }
        StageDragged?.Invoke(drag.Point.Stage, temperature, drag.Gpu, drag.Point.CpuRpm, drag.Point.GpuRpm, rpmDelta);
        return true;
    }

    internal void EndDrag() => _drag = null;

    internal int ResolveInsertTemperature(double x, bool? snapOverride = null)
    {
        int temp = MouseTemperature(x);
        if (snapOverride ?? IsGridSnapActive)
            temp = Math.Clamp(WpfFanCurveControl.SnapToNearestTick(temp, GetVisibleTemperatureGridTicks()), LowTemperature, HighTemperature);
        return temp;
    }

    protected override void OnMouseRightButtonUp(MouseButtonEventArgs e)
    {
        base.OnMouseRightButtonUp(e);
        if (!CanRemove) return;
        Point mouse = e.GetPosition(this);
        var point = _stages.Where(p => p.Stage >= 0 && IsPlottable(p, IsGpu))
            .OrderBy(p => (HandlePosition(p, IsGpu) - mouse).LengthSquared).FirstOrDefault();
        if (point is null || point.IsLeadIn || (HandlePosition(point, IsGpu) - mouse).LengthSquared > 100) return;
        StageRemoved?.Invoke(point.Stage);
        e.Handled = true;
    }

    protected override void OnMouseLeftButtonDown(MouseButtonEventArgs e)
    {
        base.OnMouseLeftButtonDown(e);
        var mouse = e.GetPosition(this);
        if (BeginDragAt(mouse))
        {
            Focus();
            CaptureMouse();
            e.Handled = true;
        }
        else if (CanAdd && e.ClickCount == 2 && Plot.Contains(mouse))
        {
            Focus();
            StageAdded?.Invoke(ResolveInsertTemperature(mouse.X));
            e.Handled = true;
        }
    }

    private int MouseTemperature(double x) => Math.Clamp(
        (int)Math.Round(LowTemperature + (x - Plot.Left) * (HighTemperature - LowTemperature) / Plot.Width),
        LowTemperature, HighTemperature);

    protected override void OnMouseMove(MouseEventArgs e)
    {
        base.OnMouseMove(e);
        if (_drag is null || !IsMouseCaptured || !e.LeftButton.Equals(MouseButtonState.Pressed))
        {
            var mouse = e.GetPosition(this);
            var hoverPoint = (from point in _stages
                              where point.Stage >= 0
                              let gpu = IsGpu
                              where IsPlottable(point, gpu)
                              let distance = (HandlePosition(point, gpu) - mouse).LengthSquared
                              where distance <= 120
                              orderby distance
                              select point).FirstOrDefault();
            int hover = hoverPoint?.Stage ?? -1;
            Cursor = hoverPoint is null ? Cursors.Arrow
                : hoverPoint.IsLeadIn ? Cursors.SizeNS : Cursors.SizeAll;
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
        if (_drag is not null && _dragged && e.Key is Key.LeftShift or Key.RightShift)
        {
            MoveDragTo(_lastDragPosition);
            return;
        }
        var editable = _stages.Where(p => p.Stage >= 0 && IsPlottable(p, IsGpu)).ToArray();
        if (editable.Length == 0 && e.Key != Key.Insert) return;
        int index = Array.FindIndex(editable, p => p.Stage == _selected);
        if (e.Key == Key.Insert && CanAdd)
        {
            bool gpu = IsGpu;
            var tempPoints = editable.Where(p => !p.IsLeadIn).ToArray();
            int tempIndex = Array.FindIndex(tempPoints, p => p.Stage == _selected);
            int temperature = tempPoints.Length < 2 ? 60 : tempIndex < 0 || tempIndex == tempPoints.Length - 1
                ? (tempPoints[0].TemperatureFor(gpu) + tempPoints[1].TemperatureFor(gpu)) / 2
                : (tempPoints[tempIndex].TemperatureFor(gpu) + tempPoints[tempIndex + 1].TemperatureFor(gpu)) / 2;
            StageAdded?.Invoke(temperature);
        }
        else if (e.Key == Key.Delete && CanRemove && index >= 0 && editable[index].Stage > 0)
            StageRemoved?.Invoke(_selected);
        else if (e.Key is Key.Left or Key.Right)
            StageSelected?.Invoke(editable[Math.Clamp(index + (e.Key == Key.Left ? -1 : 1), 0, editable.Length - 1)].Stage);
        else if (e.Key is Key.Up or Key.Down && index >= 0)
        {
            var point = editable[index];
            bool gpu = IsGpu;
            StageDragged?.Invoke(point.Stage, point.IsLeadIn ? -1 : point.TemperatureFor(gpu), gpu,
                point.CpuRpm, point.GpuRpm, e.Key == Key.Up ? 50 : -50);
        }
        else return;
        e.Handled = true;
    }

    protected override void OnKeyUp(KeyEventArgs e)
    {
        base.OnKeyUp(e);
        if (_drag is not null && _dragged && e.Key is Key.LeftShift or Key.RightShift)
            MoveDragTo(_lastDragPosition);
    }
}
