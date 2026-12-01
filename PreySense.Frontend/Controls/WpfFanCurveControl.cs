using System;
using System.Globalization;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;
using PreySense.Mode;

namespace PreySense.Frontend.Controls;

/// <summary>Editable software cooling-request graph (X = °C, Y = requested percentage).</summary>
public sealed class WpfFanCurveControl : FrameworkElement
{
    public static readonly DependencyProperty MaximumRpmProperty = DependencyProperty.Register(
        nameof(MaximumRpm), typeof(int), typeof(WpfFanCurveControl),
        new FrameworkPropertyMetadata(6400, FrameworkPropertyMetadataOptions.AffectsRender), value => (int)value > 0);
    public int MaximumRpm { get => (int)GetValue(MaximumRpmProperty); set => SetValue(MaximumRpmProperty, value); }

    public static readonly DependencyProperty ValuesProperty = DependencyProperty.Register(
        nameof(Values), typeof(int[]), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty TemperaturesProperty = DependencyProperty.Register(
        nameof(Temperatures), typeof(int[]), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty LeadInDutyProperty = DependencyProperty.Register(
        nameof(LeadInDuty), typeof(int?), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty AccentProperty = DependencyProperty.Register(
        nameof(Accent), typeof(Brush), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(Brushes.SkyBlue, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty TextBrushProperty = DependencyProperty.Register(
        nameof(TextBrush), typeof(Brush), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(Brushes.Gray, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty GridBrushProperty = DependencyProperty.Register(
        nameof(GridBrush), typeof(Brush), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(Brushes.Gray, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty SurfaceProperty = DependencyProperty.Register(
        nameof(Surface), typeof(Brush), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(Brushes.Transparent, FrameworkPropertyMetadataOptions.AffectsRender));

    public int[] Values { get => (int[]?)GetValue(ValuesProperty) ?? Array.Empty<int>(); set => SetValue(ValuesProperty, value); }
    public int[] Temperatures { get => (int[]?)GetValue(TemperaturesProperty) ?? Array.Empty<int>(); set => SetValue(TemperaturesProperty, value); }
    /// <summary>Duty held from the left edge until the first stage point (pre-first-rise floor).</summary>
    public int? LeadInDuty { get => (int?)GetValue(LeadInDutyProperty); set => SetValue(LeadInDutyProperty, value); }
    public Brush Accent { get => (Brush)GetValue(AccentProperty); set => SetValue(AccentProperty, value); }
    public Brush TextBrush { get => (Brush)GetValue(TextBrushProperty); set => SetValue(TextBrushProperty, value); }
    public Brush GridBrush { get => (Brush)GetValue(GridBrushProperty); set => SetValue(GridBrushProperty, value); }
    public Brush Surface { get => (Brush)GetValue(SurfaceProperty); set => SetValue(SurfaceProperty, value); }

    private int _selectedIndex = -1;
    public int SelectedIndex
    {
        get => _selectedIndex;
        set
        {
            if (_selectedIndex == value) return;
            _selectedIndex = value;
            InvalidateVisual();
            SelectionChanged?.Invoke(this, EventArgs.Empty);
        }
    }

    public event EventHandler? Edited;
    public event EventHandler? SelectionChanged;

    private bool _editingPoint, _dragging;
    private Point _dragOrigin;
    private int _dragStartDuty;
    private int _dragStartCelsius;
    private int[] _dragStartValues = Array.Empty<int>();

    public WpfFanCurveControl()
    {
        Focusable = true;
        Cursor = Cursors.Arrow;
        SetResourceReference(AccentProperty, "AccentBrush");
        SetResourceReference(TextBrushProperty, "TextSecondaryBrush");
        // SeparatorBrush stays visible in Glass (Border* brushes are cleared there).
        SetResourceReference(GridBrushProperty, "SeparatorBrush");
        // Transparent so the window shell shows through (Glass shell is already tinted;
        // painting WindowShellBgBrush again would double the alpha).
        SetResourceReference(SurfaceProperty, "TransparentBrush");
    }

    public const int MinCelsius = 40;
    public const int MaxCelsius = 100;

    private Rect Plot => new(32, 14, Math.Max(1, ActualWidth - 48), Math.Max(1, ActualHeight - 42));
    private int PointCount => Values.Length;

    private double CelsiusToX(int celsius)
    {
        var r = Plot;
        double t = Math.Clamp(celsius, MinCelsius, MaxCelsius);
        return r.Left + r.Width * (t - MinCelsius) / (MaxCelsius - MinCelsius);
    }

    private Point At(int index, int duty)
    {
        int celsius = index < Temperatures.Length ? Temperatures[index] : MinCelsius;
        return new(CelsiusToX(celsius), Plot.Bottom - Plot.Height * Math.Clamp(duty, 0, 100) / 100.0);
    }

    private Pen? _cachedGridPen;
    private Brush? _lastGridBrush;
    private Color? _lastGridColor;
    private Pen? _cachedAccentPen;
    private Brush? _lastAccentBrush;
    private Color? _lastAccentColor;
    private Typeface? _cachedTypeface;
    private Brush? _lastLabelBrush;
    private Color? _lastLabelColor;
    private double _lastLabelDpi = double.NaN;
    private readonly FormattedText?[] _cachedPercentLabels = new FormattedText?[6];
    private readonly Dictionary<int, FormattedText> _cachedTempLabels = new();

    protected override void OnRender(DrawingContext dc)
    {
        base.OnRender(dc);
        dc.DrawRectangle(Surface, null, new Rect(RenderSize));
        var plot = Plot;
        var gridColor = (GridBrush as SolidColorBrush)?.Color;
        if (!ReferenceEquals(GridBrush, _lastGridBrush) || _lastGridColor != gridColor || _cachedGridPen == null)
        {
            _lastGridBrush = GridBrush;
            _lastGridColor = gridColor;
            _cachedGridPen = new Pen(GridBrush, 1);
            if (GridBrush.IsFrozen) _cachedGridPen.Freeze();
        }
        double dpi = VisualTreeHelper.GetDpi(this).PixelsPerDip;
        var labelColor = (TextBrush as SolidColorBrush)?.Color;
        if (!ReferenceEquals(TextBrush, _lastLabelBrush) || _lastLabelColor != labelColor || _lastLabelDpi != dpi)
        {
            _lastLabelBrush = TextBrush;
            _lastLabelColor = labelColor;
            _lastLabelDpi = dpi;
            Array.Clear(_cachedPercentLabels);
            _cachedTempLabels.Clear();
        }
        var thin = _cachedGridPen;
        for (int idx = 0, percent = 0; percent <= 100; percent += 20, idx++)
        {
            double y = plot.Bottom - plot.Height * percent / 100;
            dc.DrawLine(thin, new(plot.Left, y), new(plot.Right, y));
            var label = _cachedPercentLabels[idx] ??= CreateLabel(percent + "%", dpi);
            dc.DrawText(label, new(0, y - 7));
        }
        // X legend uses each visible stage's °C, not a fixed 5/10°C grid.
        for (int i = 0; i < Temperatures.Length; i++)
        {
            int temp = Temperatures[i];
            double x = CelsiusToX(temp);
            dc.DrawLine(thin, new(x, plot.Top), new(x, plot.Bottom));
            if (!_cachedTempLabels.TryGetValue(temp, out var label))
            {
                label = CreateLabel(temp + "°", dpi);
                _cachedTempLabels[temp] = label;
            }
            dc.DrawText(label, new(x - 10, plot.Bottom + 7));
        }
        if (PointCount == 0) return;
        var accentColor = (Accent as SolidColorBrush)?.Color;
        if (!ReferenceEquals(Accent, _lastAccentBrush) || _lastAccentColor != accentColor || _cachedAccentPen == null)
        {
            _lastAccentBrush = Accent;
            _lastAccentColor = accentColor;
            _cachedAccentPen = new Pen(Accent, 2);
            if (Accent.IsFrozen) _cachedAccentPen.Freeze();
        }
        var line = _cachedAccentPen;
        int leadDuty = LeadInDuty ?? Values[0];
        Point first = At(0, Values[0]);
        Point last = At(PointCount - 1, Values[PointCount - 1]);
        double leadY = plot.Bottom - plot.Height * Math.Clamp(leadDuty, 0, 100) / 100.0;
        // Hold duty on Y until the next stage X (step curve), with lead-in/out.
        dc.DrawLine(line, new(plot.Left, leadY), new(first.X, leadY));
        if (Math.Abs(leadY - first.Y) > 0.5)
            dc.DrawLine(line, new(first.X, leadY), first);
        for (int i = 1; i < PointCount; i++)
        {
            Point previous = At(i - 1, Values[i - 1]);
            Point next = At(i, Values[i]);
            dc.DrawLine(line, previous, new(next.X, previous.Y));
            if (Math.Abs(previous.Y - next.Y) > 0.5)
                dc.DrawLine(line, new(next.X, previous.Y), next);
        }
        if (last.X < plot.Right)
            dc.DrawLine(line, last, new(plot.Right, last.Y));
        for (int i = 0; i < PointCount; i++)
            dc.DrawEllipse(i == SelectedIndex ? Accent : Surface, line, At(i, Values[i]), i == SelectedIndex ? 5 : 3, i == SelectedIndex ? 5 : 3);
    }

    private FormattedText CreateLabel(string text, double dpi)
    {
        _cachedTypeface ??= new Typeface((FontFamily?)TryFindResource("AppFontFamily") ?? new FontFamily("Segoe UI"),
            FontStyles.Normal, FontWeights.Normal, FontStretches.Normal);
        return new FormattedText(text, CultureInfo.CurrentUICulture, FlowDirection.LeftToRight,
            _cachedTypeface, 10, TextBrush, dpi);
    }

    private int HitPoint(Point p)
    {
        if (PointCount == 0) return -1;
        int hit = -1;
        double distance = 12 * 12;
        for (int i = 0; i < PointCount; i++)
        {
            Vector delta = p - At(i, Values[i]);
            if (delta.LengthSquared <= distance) { hit = i; distance = delta.LengthSquared; }
        }
        return hit;
    }

    public static void SetDuty(int[] values, int index, int duty)
    {
        if (values is null || index < 0 || index >= values.Length) return;
        values[index] = Math.Clamp(duty, 0, 100);
        for (int i = index - 1; i >= 0; i--)
            values[i] = Math.Min(values[i], values[index]);
        for (int i = index + 1; i < values.Length; i++)
            values[i] = Math.Max(values[i], values[index]);
    }

    public static (int Min, int Max) DutyBounds(int[] values, int index)
    {
        if (values is null || index < 0 || index >= values.Length) return (0, 100);
        int min = index == 0 ? 0 : values[index - 1];
        int max = index == values.Length - 1 ? 100 : values[index + 1];
        return min <= max ? (min, max) : (max, min);
    }

    public static void SetTemperature(int[] temperatures, int index, int celsius)
    {
        if (temperatures is null || index < 0 || index >= temperatures.Length) return;
        var (min, max) = TemperatureBounds(temperatures, index);
        temperatures[index] = Math.Clamp(celsius, min, max);
    }

    public static (int Min, int Max) TemperatureBounds(int[] temperatures, int index)
    {
        if (temperatures is null || index < 0 || index >= temperatures.Length)
            return (MinCelsius, MaxCelsius);
        // Strictly unique X: cannot share a °C with the previous or next point.
        int min = index == 0 ? MinCelsius : temperatures[index - 1] + 1;
        int max = index == temperatures.Length - 1 ? MaxCelsius : temperatures[index + 1] - 1;
        if (min > max) return (temperatures[index], temperatures[index]);
        return (min, max);
    }

    private int XToCelsius(double x)
    {
        var r = Plot;
        if (r.Width <= 0) return MinCelsius;
        double t = (x - r.Left) / r.Width;
        return (int)Math.Round(MinCelsius + Math.Clamp(t, 0, 1) * (MaxCelsius - MinCelsius));
    }

    private bool BeginPointEdit(Point p)
    {
        int hit = HitPoint(p);
        if (hit < 0)
        {
            if (SelectedIndex >= 0) SelectedIndex = -1;
            return false;
        }
        SelectedIndex = hit;
        _dragOrigin = p;
        _dragStartDuty = Values[hit];
        _dragStartValues = (int[])Values.Clone();
        _dragStartCelsius = hit < Temperatures.Length ? Temperatures[hit] : MinCelsius;
        _editingPoint = true;
        _dragging = false;
        return true;
    }

    private void DragPoint(Point p)
    {
        if (!_editingPoint || PointCount == 0 || SelectedIndex < 0) return;
        double deltaX = p.X - _dragOrigin.X;
        double deltaY = _dragOrigin.Y - p.Y;
        if (!_dragging
            && Math.Abs(deltaX) < SystemParameters.MinimumHorizontalDragDistance
            && Math.Abs(deltaY) < SystemParameters.MinimumVerticalDragDistance)
            return;
        _dragging = true;
        int previousDuty = Values[SelectedIndex];
        int previousCelsius = SelectedIndex < Temperatures.Length ? Temperatures[SelectedIndex] : MinCelsius;
        if (_dragStartValues.Length == Values.Length)
            Array.Copy(_dragStartValues, Values, Values.Length);
        SetDuty(Values, SelectedIndex, _dragStartDuty + (int)Math.Round(deltaY / Plot.Height * 100));
        if (SelectedIndex < Temperatures.Length)
            SetTemperature(Temperatures, SelectedIndex, XToCelsius(CelsiusToX(_dragStartCelsius) + deltaX));
        if (Values[SelectedIndex] == previousDuty
            && (SelectedIndex >= Temperatures.Length || Temperatures[SelectedIndex] == previousCelsius))
            return;
        InvalidateVisual();
        Edited?.Invoke(this, EventArgs.Empty);
    }

    private void EndPointEdit(bool cancel = false)
    {
        if (cancel && _editingPoint && _dragging && PointCount > 0 && SelectedIndex >= 0)
        {
            if (_dragStartValues.Length == Values.Length)
                Array.Copy(_dragStartValues, Values, Values.Length);
            if (SelectedIndex < Temperatures.Length)
                SetTemperature(Temperatures, SelectedIndex, _dragStartCelsius);
            InvalidateVisual();
            Edited?.Invoke(this, EventArgs.Empty);
        }
        _editingPoint = _dragging = false;
        _dragStartValues = Array.Empty<int>();
        if (IsMouseCaptured) ReleaseMouseCapture();
    }

    protected override void OnMouseLeftButtonDown(MouseButtonEventArgs e)
    {
        base.OnMouseLeftButtonDown(e);
        if (!IsEnabled || !BeginPointEdit(e.GetPosition(this))) return;
        Focus(); CaptureMouse(); e.Handled = true;
    }

    protected override void OnMouseMove(MouseEventArgs e)
    {
        base.OnMouseMove(e);
        if (!IsEnabled) { Cursor = Cursors.Arrow; return; }
        if (IsMouseCaptured) DragPoint(e.GetPosition(this));
        else Cursor = HitPoint(e.GetPosition(this)) >= 0 ? Cursors.SizeAll : Cursors.Arrow;
    }

    protected override void OnMouseLeftButtonUp(MouseButtonEventArgs e)
    {
        base.OnMouseLeftButtonUp(e);
        if (IsMouseCaptured) { EndPointEdit(); e.Handled = true; }
    }

    protected override void OnLostMouseCapture(MouseEventArgs e)
    {
        _editingPoint = _dragging = false;
        base.OnLostMouseCapture(e);
    }

    protected override void OnKeyDown(KeyEventArgs e)
    {
        base.OnKeyDown(e);
        if (!IsEnabled) return;
        if (e.Key == Key.Escape)
        {
            if (_editingPoint) { EndPointEdit(cancel: true); e.Handled = true; return; }
            if (SelectedIndex >= 0) { SelectedIndex = -1; e.Handled = true; return; }
        }
        if (PointCount == 0 || _editingPoint) return;
        if (e.Key == Key.Left) SelectedIndex = SelectedIndex < 0 ? 0 : Math.Max(0, SelectedIndex - 1);
        else if (e.Key == Key.Right) SelectedIndex = SelectedIndex < 0 ? 0 : Math.Min(PointCount - 1, SelectedIndex + 1);
        else if (e.Key is Key.Up or Key.Down)
        {
            if (SelectedIndex < 0) return;
            SetDuty(Values, SelectedIndex, Values[SelectedIndex] + (e.Key == Key.Up ? 1 : -1));
            InvalidateVisual();
            Edited?.Invoke(this, EventArgs.Empty);
        }
        else return;
        e.Handled = true;
    }
}
