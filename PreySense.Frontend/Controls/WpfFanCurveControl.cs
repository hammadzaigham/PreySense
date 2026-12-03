using System;
using System.Collections.Generic;
using System.Globalization;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;

namespace PreySense.Frontend.Controls;

/// <summary>Editable software cooling-request graph (X = °C, Y = target RPM or boost %).</summary>
public sealed class WpfFanCurveControl : FrameworkElement
{
    public static readonly DependencyProperty UseRpmModeProperty = DependencyProperty.Register(
        nameof(UseRpmMode), typeof(bool), typeof(WpfFanCurveControl),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsRender));
    public bool UseRpmMode { get => (bool)GetValue(UseRpmModeProperty); set => SetValue(UseRpmModeProperty, value); }

    public static readonly DependencyProperty RestrictBelowFactoryProperty = DependencyProperty.Register(
        nameof(RestrictBelowFactory), typeof(bool), typeof(WpfFanCurveControl),
        new FrameworkPropertyMetadata(true, FrameworkPropertyMetadataOptions.AffectsRender));
    /// <summary>When true, shade and clamp below the factory reference (software headroom backends).</summary>
    public bool RestrictBelowFactory { get => (bool)GetValue(RestrictBelowFactoryProperty); set => SetValue(RestrictBelowFactoryProperty, value); }

    public static readonly DependencyProperty MinYValueProperty = DependencyProperty.Register(
        nameof(MinYValue), typeof(int), typeof(WpfFanCurveControl),
        new FrameworkPropertyMetadata(0, FrameworkPropertyMetadataOptions.AffectsRender));
    public int MinYValue { get => (int)GetValue(MinYValueProperty); set => SetValue(MinYValueProperty, value); }

    public static readonly DependencyProperty MaxEditableYValueProperty = DependencyProperty.Register(
        nameof(MaxEditableYValue), typeof(int), typeof(WpfFanCurveControl),
        new FrameworkPropertyMetadata(0, FrameworkPropertyMetadataOptions.AffectsRender));
    public int MaxEditableYValue { get => (int)GetValue(MaxEditableYValueProperty); set => SetValue(MaxEditableYValueProperty, value); }

    public static readonly DependencyProperty IsLinearCurveProperty = DependencyProperty.Register(
        nameof(IsLinearCurve), typeof(bool), typeof(WpfFanCurveControl),
        new FrameworkPropertyMetadata(true, FrameworkPropertyMetadataOptions.AffectsRender));
    public bool IsLinearCurve { get => (bool)GetValue(IsLinearCurveProperty); set => SetValue(IsLinearCurveProperty, value); }

    public static readonly DependencyProperty LockFirstPointAtZeroProperty = DependencyProperty.Register(
        nameof(LockFirstPointAtZero), typeof(bool), typeof(WpfFanCurveControl),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsRender));
    /// <summary>When true, index 0 is locked at zero demand (horizontal drag only, no delete). Defaults to false so the first point accepts any RPM in hardware bounds.</summary>
    public bool LockFirstPointAtZero { get => (bool)GetValue(LockFirstPointAtZeroProperty); set => SetValue(LockFirstPointAtZeroProperty, value); }

    public Func<int, int>? RpmEvaluator { get; set; }

    public static readonly DependencyProperty MaximumRpmProperty = DependencyProperty.Register(
        nameof(MaximumRpm), typeof(int), typeof(WpfFanCurveControl),
        new FrameworkPropertyMetadata(6400, FrameworkPropertyMetadataOptions.AffectsRender), value => (int)value > 0);
    public int MaximumRpm { get => (int)GetValue(MaximumRpmProperty); set => SetValue(MaximumRpmProperty, value); }

    public static readonly DependencyProperty ValuesProperty = DependencyProperty.Register(
        nameof(Values), typeof(int[]), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty BoostValuesProperty = DependencyProperty.Register(
        nameof(BoostValues), typeof(int[]), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty TemperaturesProperty = DependencyProperty.Register(
        nameof(Temperatures), typeof(int[]), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty LeadInDutyProperty = DependencyProperty.Register(
        nameof(LeadInDuty), typeof(int?), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty FactoryTemperaturesProperty = DependencyProperty.Register(
        nameof(FactoryTemperatures), typeof(int[]), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty FactoryRpmsProperty = DependencyProperty.Register(
        nameof(FactoryRpms), typeof(int[]), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty LeadInFactoryRpmProperty = DependencyProperty.Register(
        nameof(LeadInFactoryRpm), typeof(int?), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty AccentProperty = DependencyProperty.Register(
        nameof(Accent), typeof(Brush), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(Brushes.SkyBlue, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty TextBrushProperty = DependencyProperty.Register(
        nameof(TextBrush), typeof(Brush), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(Brushes.Gray, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty GridBrushProperty = DependencyProperty.Register(
        nameof(GridBrush), typeof(Brush), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(Brushes.Gray, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty SurfaceProperty = DependencyProperty.Register(
        nameof(Surface), typeof(Brush), typeof(WpfFanCurveControl), new FrameworkPropertyMetadata(Brushes.Transparent, FrameworkPropertyMetadataOptions.AffectsRender));

    public int[] Values { get => (int[]?)GetValue(ValuesProperty) ?? Array.Empty<int>(); set => SetValue(ValuesProperty, value); }
    public int[] BoostValues { get => (int[]?)GetValue(BoostValuesProperty) ?? Array.Empty<int>(); set => SetValue(BoostValuesProperty, value); }
    public int[] Temperatures { get => (int[]?)GetValue(TemperaturesProperty) ?? Array.Empty<int>(); set => SetValue(TemperaturesProperty, value); }
    /// <summary>Value held from the left edge until the first stage point (pre-first-rise floor).</summary>
    public int? LeadInDuty { get => (int?)GetValue(LeadInDutyProperty); set => SetValue(LeadInDutyProperty, value); }

    public int[] FactoryTemperatures { get => (int[]?)GetValue(FactoryTemperaturesProperty) ?? Array.Empty<int>(); set => SetValue(FactoryTemperaturesProperty, value); }
    public int[] FactoryRpms { get => (int[]?)GetValue(FactoryRpmsProperty) ?? Array.Empty<int>(); set => SetValue(FactoryRpmsProperty, value); }
    public int? LeadInFactoryRpm { get => (int?)GetValue(LeadInFactoryRpmProperty); set => SetValue(LeadInFactoryRpmProperty, value); }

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
    public event EventHandler<(int TempC, int Value)>? PointAddRequested;
    public event EventHandler<int>? PointRemoveRequested;

    private bool _editingPoint, _dragging;
    private int _hoverIndex = -1;
    private Point _dragOrigin;
    private int _dragStartValue;
    private int _dragStartCelsius;
    private int[] _dragStartValues = Array.Empty<int>();

    public WpfFanCurveControl()
    {
        Focusable = true;
        Cursor = Cursors.Arrow;
        SetResourceReference(AccentProperty, "AccentBrush");
        SetResourceReference(TextBrushProperty, "TextSecondaryBrush");
        SetResourceReference(GridBrushProperty, "SeparatorBrush");
        SetResourceReference(SurfaceProperty, "TransparentBrush");
    }

    public const int MinCelsius = 30;
    public const int MaxCelsius = 100;
    public const int MinEditableCelsius = 1;
    public const int MaxEditableCelsius = MaxCelsius;
    internal const int TemperatureGridStepCelsius = 10;

    internal int CurrentPlotMinCelsius => PlotMinCelsius;

    private int PlotMinCelsius
    {
        get
        {
            int min = MinCelsius;
            foreach (int t in Temperatures)
                if (t >= MinEditableCelsius && t < min) min = Math.Max(0, (t / TemperatureGridStepCelsius) * TemperatureGridStepCelsius);
            foreach (int t in FactoryTemperatures)
                if (t >= MinEditableCelsius && t < min) min = Math.Max(0, (t / TemperatureGridStepCelsius) * TemperatureGridStepCelsius);
            return min;
        }
    }

    private int MaxYValue => UseRpmMode ? Math.Max(1000, MaximumRpm) : 100;
    private int EditableMaxYValue => MaxEditableYValue > 0 ? Math.Min(MaxYValue, MaxEditableYValue) : MaxYValue;

    private Rect Plot => new(UseRpmMode ? 46 : 34, 12, Math.Max(1, ActualWidth - (UseRpmMode ? 62 : 50)), Math.Max(1, ActualHeight - 38));
    private int PointCount => Values.Length;

    private double CelsiusToX(int celsius)
    {
        var r = Plot;
        int minC = PlotMinCelsius;
        int maxC = Math.Max(minC + 1, MaxCelsius);
        double t = Math.Clamp(celsius, minC, maxC);
        return r.Left + r.Width * (t - minC) / (maxC - minC);
    }

    private double ValueToY(int value)
    {
        var r = Plot;
        double max = MaxYValue;
        return r.Bottom - r.Height * Math.Clamp(value, 0, max) / max;
    }

    private Point At(int index, int value)
    {
        int celsius = index < Temperatures.Length ? Temperatures[index] : MinCelsius;
        return new(CelsiusToX(celsius), ValueToY(value));
    }

    public int FactoryRpmAtTemperature(int celsius)
    {
        if (!RestrictBelowFactory) return 0;
        int rpm = LeadInFactoryRpm ?? 0;
        for (int i = 0; i < FactoryTemperatures.Length && i < FactoryRpms.Length; i++)
        {
            if (celsius >= FactoryTemperatures[i])
                rpm = FactoryRpms[i];
            else
                break;
        }
        return Math.Clamp(rpm, 0, MaxYValue);
    }

    private Pen? _cachedGridPen;
    private Brush? _lastGridBrush;
    private Color? _lastGridColor;
    private Pen? _cachedAccentPen;
    private Brush? _lastAccentBrush;
    private Color? _lastAccentColor;
    private Pen? _cachedFactoryPen;
    private Brush? _lastFactoryBrush;
    private Color? _lastFactoryColor;
    private Brush? _cachedUnavailableBrush;
    private Typeface? _cachedTypeface;
    private Brush? _lastLabelBrush;
    private Color? _lastLabelColor;
    private double _lastLabelDpi = double.NaN;
    private int _lastLabelMaxY = -1;
    private bool _lastLabelRpmMode;
    private readonly FormattedText?[] _cachedYLabels = new FormattedText?[11];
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
        int maxY = MaxYValue;
        if (!ReferenceEquals(TextBrush, _lastLabelBrush) || _lastLabelColor != labelColor ||
            _lastLabelDpi != dpi || _lastLabelMaxY != maxY || _lastLabelRpmMode != UseRpmMode)
        {
            _lastLabelBrush = TextBrush;
            _lastLabelColor = labelColor;
            _lastLabelDpi = dpi;
            _lastLabelMaxY = maxY;
            _lastLabelRpmMode = UseRpmMode;
            Array.Clear(_cachedYLabels);
            _cachedTempLabels.Clear();
        }

        var thin = _cachedGridPen;
        int[] yTicks = GetVisibleValueGridTicks();
        for (int idx = 0; idx < yTicks.Length; idx++)
        {
            int tick = yTicks[idx];
            double y = UseRpmMode ? ValueToY(tick) : plot.Bottom - plot.Height * tick / 100.0;
            dc.DrawLine(thin, new(plot.Left, y), new(plot.Right, y));
            var label = _cachedYLabels[idx] ??= CreateLabel(
                UseRpmMode ? tick.ToString("N0", CultureInfo.CurrentUICulture) : tick + "%", dpi);
            dc.DrawText(label, new(Math.Max(0, plot.Left - label.Width - 6), y - label.Height / 2));
        }

        int minC = PlotMinCelsius;
        int maxC = MaxCelsius;
        foreach (int temp in GetVisibleTemperatureGridTicks())
        {
            double x = CelsiusToX(temp);
            dc.DrawLine(thin, new(x, plot.Top), new(x, plot.Bottom));
            if (!_cachedTempLabels.TryGetValue(temp, out var label))
            {
                label = CreateLabel(temp + "°", dpi);
                _cachedTempLabels[temp] = label;
            }
            dc.DrawText(label, new(x - label.Width / 2, plot.Bottom + 6));
        }

        if (FactoryRpms.Length > 0)
        {
            dc.PushClip(new RectangleGeometry(plot));
            DrawFactoryReference(dc, plot, labelColor);
            dc.Pop();
        }

        if (PointCount == 0) return;
        dc.PushClip(new RectangleGeometry(new Rect(plot.X - 8, plot.Y - 8, plot.Width + 16, plot.Height + 16)));
        var accentColor = (Accent as SolidColorBrush)?.Color;
        if (!ReferenceEquals(Accent, _lastAccentBrush) || _lastAccentColor != accentColor || _cachedAccentPen == null)
        {
            _lastAccentBrush = Accent;
            _lastAccentColor = accentColor;
            _cachedAccentPen = new Pen(Accent, 2);
            if (Accent.IsFrozen) _cachedAccentPen.Freeze();
        }
        var line = _cachedAccentPen;
        Point first = At(0, Values[0]);
        Point last = At(PointCount - 1, Values[PointCount - 1]);
        int leadValue = LeadInDuty ?? Values[0];
        double leadY = ValueToY(leadValue);

        if (UseRpmMode && RpmEvaluator is { } eval)
        {
            int prevT = minC;
            int prevRpm = eval(prevT);
            for (int t = minC + 1; t <= maxC; t++)
            {
                int rpm = eval(t);
                if (IsLinearCurve)
                {
                    dc.DrawLine(line, new(CelsiusToX(prevT), ValueToY(prevRpm)), new(CelsiusToX(t), ValueToY(rpm)));
                }
                else
                {
                    double x0 = CelsiusToX(prevT), x1 = CelsiusToX(t);
                    double y0 = ValueToY(prevRpm), y1 = ValueToY(rpm);
                    dc.DrawLine(line, new(x0, y0), new(x1, y0));
                    if (Math.Abs(y0 - y1) > 0.5)
                        dc.DrawLine(line, new(x1, y0), new(x1, y1));
                }
                prevT = t;
                prevRpm = rpm;
            }
        }
        else if (IsLinearCurve)
        {
            dc.DrawLine(line, new(plot.Left, leadY), new(first.X, leadY));
            if (Math.Abs(leadY - first.Y) > 0.5)
                dc.DrawLine(line, new(first.X, leadY), first);

            bool hasZeroBoostInfo = UseRpmMode && BoostValues.Length == PointCount;
            for (int i = 1; i < PointCount; i++)
            {
                int t0 = i - 1 < Temperatures.Length ? Temperatures[i - 1] : MinCelsius;
                int t1 = i < Temperatures.Length ? Temperatures[i] : MaxCelsius;
                int v0 = Values[i - 1];
                int v1 = Values[i];

                if (hasZeroBoostInfo && BoostValues[i - 1] == 0 && BoostValues[i] == 0)
                {
                    DrawSteppedFactorySegment(dc, line, t0, t1, v0, v1);
                }
                else if (UseRpmMode && t1 > t0)
                {
                    int prevT = t0;
                    int prevEff = Math.Max(v0, FactoryRpmAtTemperature(t0));
                    for (int t = t0 + 1; t <= t1; t++)
                    {
                        double frac = (t - t0) / (double)(t1 - t0);
                        int interp = (int)Math.Round(v0 + (v1 - v0) * frac, MidpointRounding.AwayFromZero);
                        int floor = FactoryRpmAtTemperature(t);
                        int eff = Math.Max(interp, floor);
                        dc.DrawLine(line, new(CelsiusToX(prevT), ValueToY(prevEff)), new(CelsiusToX(t), ValueToY(eff)));
                        prevT = t;
                        prevEff = eff;
                    }
                }
                else
                {
                    dc.DrawLine(line, At(i - 1, v0), At(i, v1));
                }
            }
            if (last.X < plot.Right)
            {
                if (UseRpmMode)
                {
                    int tLast = PointCount - 1 < Temperatures.Length ? Temperatures[PointCount - 1] : MaxCelsius;
                    int prevT = tLast;
                    int prevEff = Math.Max(Values[PointCount - 1], FactoryRpmAtTemperature(tLast));
                    for (int t = tLast + 1; t <= MaxCelsius; t++)
                    {
                        int eff = Math.Max(Values[PointCount - 1], FactoryRpmAtTemperature(t));
                        dc.DrawLine(line, new(CelsiusToX(prevT), ValueToY(prevEff)), new(CelsiusToX(t), ValueToY(eff)));
                        prevT = t;
                        prevEff = eff;
                    }
                }
                else
                {
                    dc.DrawLine(line, last, new(plot.Right, last.Y));
                }
            }
        }
        else
        {
            if (UseRpmMode)
            {
                int tFirst = Temperatures.Length > 0 ? Temperatures[0] : MinCelsius;
                if (tFirst > MinCelsius)
                    DrawSteppedFactorySegment(dc, line, MinCelsius, tFirst, leadValue, Values[0]);
                for (int i = 1; i < PointCount; i++)
                {
                    int t0 = i - 1 < Temperatures.Length ? Temperatures[i - 1] : MinCelsius;
                    int t1 = i < Temperatures.Length ? Temperatures[i] : MaxCelsius;
                    DrawSteppedFactorySegment(dc, line, t0, t1, Values[i - 1], Values[i]);
                }
                int tLast = PointCount - 1 < Temperatures.Length ? Temperatures[PointCount - 1] : MaxCelsius;
                if (tLast < MaxCelsius)
                    DrawSteppedFactorySegment(dc, line, tLast, MaxCelsius, Values[PointCount - 1], Values[PointCount - 1]);
            }
            else
            {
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
            }
        }
        for (int i = 0; i < PointCount; i++)
        {
            if (i < Temperatures.Length && Temperatures[i] > MaxCelsius) continue;
            var pt = At(i, Values[i]);
            bool isSelected = i == SelectedIndex;
            bool isHovered = i == _hoverIndex;
            if (isSelected || isHovered)
            {
                var ringPen = new Pen(Accent, isSelected ? 1.5 : 1);
                if (Accent.IsFrozen) ringPen.Freeze();
                dc.DrawEllipse(null, ringPen, pt, isSelected ? 8 : 6.5, isSelected ? 8 : 6.5);
            }
            double r = isSelected ? 5 : (isHovered ? 4 : 3.5);
            dc.DrawEllipse(isSelected ? Accent : Surface, line, pt, r, r);
        }

        dc.Pop();
        int badgeIndex = _dragging || SelectedIndex >= 0 ? SelectedIndex : _hoverIndex;
        if (badgeIndex >= 0 && badgeIndex < PointCount && badgeIndex < Temperatures.Length && Temperatures[badgeIndex] <= MaxCelsius)
        {
            var pt = At(badgeIndex, Values[badgeIndex]);
            string readout = UseRpmMode
                ? $"{Temperatures[badgeIndex]}°C · {Values[badgeIndex]:N0} RPM"
                : $"{Temperatures[badgeIndex]}°C · {Values[badgeIndex]}%";
            DrawPointReadout(dc, plot, pt, readout, thin, dpi,
                TryFindResource("TextPrimaryBrush") as Brush ?? TextBrush,
                TryFindResource("ElevatedCardBgBrush") as Brush ?? Surface);
        }
    }

    internal static void DrawPointReadout(DrawingContext dc, Rect plot, Point point, string readout,
        Pen border, double dpi, Brush foreground, Brush background)
    {
        var text = new FormattedText(readout, CultureInfo.CurrentUICulture, FlowDirection.LeftToRight,
            new Typeface("Segoe UI"), 10.5, foreground, dpi);
        double x = Math.Clamp(point.X - text.Width / 2 - 6, plot.Left + 2,
            Math.Max(plot.Left + 2, plot.Right - text.Width - 14));
        double y = point.Y - text.Height - 16 >= plot.Top
            ? point.Y - text.Height - 14
            : Math.Min(plot.Bottom - text.Height - 6, point.Y + 12);
        dc.DrawRoundedRectangle(background, border, new Rect(x, y, text.Width + 12, text.Height + 4), 4, 4);
        dc.DrawText(text, new Point(x + 6, y + 2));
    }

    private void DrawSteppedFactorySegment(DrawingContext dc, Pen pen, int t0, int t1, int v0, int v1)
    {
        double prevX = CelsiusToX(t0);
        double prevY = ValueToY(Math.Max(v0, FactoryRpmAtTemperature(t0)));
        for (int t = t0 + 1; t <= t1; t++)
        {
            int rpm = t == t1
                ? Math.Max(v1, FactoryRpmAtTemperature(t))
                : Math.Max(v0, FactoryRpmAtTemperature(t));
            double x = CelsiusToX(t);
            double y = ValueToY(rpm);
            dc.DrawLine(pen, new(prevX, prevY), new(x, prevY));
            if (Math.Abs(prevY - y) > 0.5)
                dc.DrawLine(pen, new(x, prevY), new(x, y));
            prevX = x;
            prevY = y;
        }
    }

    private void DrawFactoryReference(DrawingContext dc, Rect plot, Color? labelColor)
    {
        if (!ReferenceEquals(TextBrush, _lastFactoryBrush) || _lastFactoryColor != labelColor || _cachedFactoryPen == null)
        {
            _lastFactoryBrush = TextBrush;
            _lastFactoryColor = labelColor;
            var mutedColor = labelColor ?? Color.FromRgb(160, 160, 160);
            var mutedBrush = new SolidColorBrush(Color.FromArgb(145, mutedColor.R, mutedColor.G, mutedColor.B));
            mutedBrush.Freeze();
            _cachedFactoryPen = new Pen(mutedBrush, 1.5) { DashStyle = DashStyles.Dash };
            _cachedFactoryPen.Freeze();

            var shadeBrush = new SolidColorBrush(Color.FromArgb(24, mutedColor.R, mutedColor.G, mutedColor.B));
            shadeBrush.Freeze();
            _cachedUnavailableBrush = shadeBrush;
        }

        int count = Math.Min(FactoryTemperatures.Length, FactoryRpms.Length);
        if (count == 0) return;

        int leadRpm = LeadInFactoryRpm ?? FactoryRpms[0];
        var segments = new List<(double X0, double X1, double Y)>(count + 1);
        double curX = plot.Left;
        double curY = ValueToY(leadRpm);

        for (int i = 0; i < count; i++)
        {
            double nextX = CelsiusToX(FactoryTemperatures[i]);
            if (nextX > curX)
                segments.Add((curX, nextX, curY));
            curX = nextX;
            curY = ValueToY(FactoryRpms[i]);
        }
        if (curX < plot.Right)
            segments.Add((curX, plot.Right, curY));

        if (RestrictBelowFactory && _cachedUnavailableBrush is not null)
        {
            foreach (var seg in segments)
            {
                double h = Math.Max(0, plot.Bottom - seg.Y);
                if (h > 0.5 && seg.X1 > seg.X0)
                    dc.DrawRectangle(_cachedUnavailableBrush, null, new Rect(seg.X0, seg.Y, seg.X1 - seg.X0, h));
            }
        }

        var pen = _cachedFactoryPen!;
        double prevY = ValueToY(leadRpm);
        for (int i = 0; i < segments.Count; i++)
        {
            var seg = segments[i];
            if (i > 0 && Math.Abs(prevY - seg.Y) > 0.5)
                dc.DrawLine(pen, new(seg.X0, prevY), new(seg.X0, seg.Y));
            dc.DrawLine(pen, new(seg.X0, seg.Y), new(seg.X1, seg.Y));
            prevY = seg.Y;
        }
    }

    private FormattedText CreateLabel(string text, double dpi)
    {
        _cachedTypeface ??= new Typeface((FontFamily?)TryFindResource("AppFontFamily") ?? new FontFamily("Segoe UI"),
            FontStyles.Normal, FontWeights.Normal, FontStretches.Normal);
        return new FormattedText(text, CultureInfo.CurrentUICulture, FlowDirection.LeftToRight,
            _cachedTypeface, 10.5, TextBrush, dpi);
    }

    private int HitPoint(Point p)
    {
        if (PointCount == 0) return -1;
        int hit = -1;
        double distance = 14 * 14;
        for (int i = 0; i < PointCount; i++)
        {
            if (i < Temperatures.Length && Temperatures[i] > MaxCelsius) continue;
            Vector delta = p - At(i, Values[i]);
            if (delta.LengthSquared <= distance) { hit = i; distance = delta.LengthSquared; }
        }
        return hit;
    }

    public static void SetDuty(int[] values, int index, int duty) =>
        SetBoundedValue(values, index, duty, 0, 100);

    public static void SetBoundedValue(int[] values, int index, int target, int minFloor, int maxCap)
    {
        if (values is null || index < 0 || index >= values.Length) return;
        values[index] = Math.Clamp(target, minFloor, maxCap);
        for (int i = index - 1; i >= 0; i--)
            values[i] = Math.Min(values[i], values[index]);
        for (int i = index + 1; i < values.Length; i++)
            values[i] = Math.Max(values[i], values[index]);
    }

    public void SetPointValue(int index, int target)
    {
        if (index < 0 || index >= Values.Length) return;
        if (LockFirstPointAtZero && index == 0)
        {
            Values[0] = UseRpmMode && RpmEvaluator is { } evaluate && Temperatures.Length > 0
                ? evaluate(Temperatures[0])
                : 0;
            return;
        }
        int editableMax = EditableMaxYValue;
        if (!RestrictBelowFactory)
        {
            Values[index] = Math.Clamp(target, Math.Max(0, MinYValue), editableMax);
            return;
        }
        int minFloor = index < Temperatures.Length ? FactoryRpmAtTemperature(Temperatures[index]) : 0;
        SetBoundedValue(Values, index, target, minFloor, editableMax);
        for (int i = LockFirstPointAtZero ? 1 : 0; i < Values.Length && i < Temperatures.Length; i++)
        {
            int floor = FactoryRpmAtTemperature(Temperatures[i]);
            if (Values[i] < floor) Values[i] = floor;
        }
    }

    public static (int Min, int Max) DutyBounds(int[] values, int index) =>
        ValueBounds(values, index, 0, 100);

    public static (int Min, int Max) ValueBounds(int[] values, int index, int minFloor, int maxCap)
    {
        if (values is null || index < 0 || index >= values.Length) return (minFloor, maxCap);
        int min = Math.Max(minFloor, index == 0 ? minFloor : values[index - 1]);
        int max = index == values.Length - 1 ? maxCap : values[index + 1];
        return min <= max ? (min, max) : (minFloor, Math.Max(minFloor, maxCap));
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
            return (MinEditableCelsius, MaxEditableCelsius);
        int min = index == 0 ? MinEditableCelsius : temperatures[index - 1] + 1;
        int max = index == temperatures.Length - 1 ? MaxEditableCelsius : Math.Min(MaxEditableCelsius, temperatures[index + 1] - 1);
        if (min > max) return (temperatures[index], temperatures[index]);
        return (min, max);
    }

    private int XToCelsius(double x)
    {
        var r = Plot;
        int minC = PlotMinCelsius;
        int maxC = Math.Max(minC + 1, MaxCelsius);
        if (r.Width <= 0) return minC;
        double t = (x - r.Left) / r.Width;
        return (int)Math.Round(minC + Math.Clamp(t, 0, 1) * (maxC - minC));
    }

    internal bool? GridSnapOverride { get; set; }
    private Point _lastDragPosition;
    private int _dragStartPlotMinCelsius = MinCelsius;
    private bool IsGridSnapActive => GridSnapOverride ?? (Keyboard.Modifiers & ModifierKeys.Shift) != 0;

    internal int[] GetVisibleTemperatureGridTicks()
    {
        int minC = PlotMinCelsius;
        int maxC = MaxCelsius;
        int firstTick = ((minC + TemperatureGridStepCelsius - 1) / TemperatureGridStepCelsius) * TemperatureGridStepCelsius;
        if (firstTick > maxC) return Array.Empty<int>();
        int count = (maxC - firstTick) / TemperatureGridStepCelsius + 1;
        var ticks = new int[count];
        for (int i = 0; i < count; i++)
            ticks[i] = firstTick + i * TemperatureGridStepCelsius;
        return ticks;
    }

    internal static int SnapTemperatureToGrid(int temperature) =>
        (int)Math.Round(temperature / (double)TemperatureGridStepCelsius, MidpointRounding.AwayFromZero) * TemperatureGridStepCelsius;

    internal int[] GetVisibleValueGridTicks()
    {
        if (UseRpmMode)
            return ComputeRpmGridTicks(MaxYValue);
        return [0, 20, 40, 60, 80, 100];
    }

    internal static int[] ComputeRpmGridTicks(int maxRpm)
    {
        const int intervals = 10;
        var ticks = new int[intervals + 1];
        for (int idx = 0; idx <= intervals; idx++)
        {
            int rpm = (int)Math.Round(maxRpm * (idx / (double)intervals) / 50.0) * 50;
            if (idx == 0) rpm = 0;
            if (idx == intervals) rpm = maxRpm;
            ticks[idx] = rpm;
        }
        return ticks;
    }

    internal static int SnapToNearestTick(int value, int[] ticks)
    {
        if (ticks is null || ticks.Length == 0) return value;
        int best = ticks[0];
        int bestDist = Math.Abs(value - best);
        for (int i = 1; i < ticks.Length; i++)
        {
            int dist = Math.Abs(value - ticks[i]);
            if (dist < bestDist)
            {
                best = ticks[i];
                bestDist = dist;
            }
        }
        return best;
    }

    internal bool BeginPointEdit(Point p)
    {
        int hit = HitPoint(p);
        if (hit < 0)
        {
            if (SelectedIndex >= 0) SelectedIndex = -1;
            return false;
        }
        SelectedIndex = hit;
        _dragOrigin = p;
        _lastDragPosition = p;
        _dragStartValue = Values[hit];
        _dragStartValues = (int[])Values.Clone();
        _dragStartCelsius = hit < Temperatures.Length ? Temperatures[hit] : MinCelsius;
        _dragStartPlotMinCelsius = PlotMinCelsius;
        _editingPoint = true;
        _dragging = false;
        return true;
    }

    internal void DragPoint(Point p, bool? snapOverride = null)
    {
        if (!_editingPoint || PointCount == 0 || SelectedIndex < 0) return;
        _lastDragPosition = p;
        double deltaX = p.X - _dragOrigin.X;
        double deltaY = _dragOrigin.Y - p.Y;
        if (!_dragging
            && Math.Abs(deltaX) < SystemParameters.MinimumHorizontalDragDistance
            && Math.Abs(deltaY) < SystemParameters.MinimumVerticalDragDistance)
            return;
        _dragging = true;
        bool snap = snapOverride ?? IsGridSnapActive;
        int previousValue = Values[SelectedIndex];
        int previousCelsius = SelectedIndex < Temperatures.Length ? Temperatures[SelectedIndex] : MinCelsius;
        if (_dragStartValues.Length == Values.Length)
            Array.Copy(_dragStartValues, Values, Values.Length);
        if (SelectedIndex < Temperatures.Length)
        {
            // Freeze the temperature span from drag start so dynamic axis expansion/contraction
            // never causes jumping, oscillation, or sensitivity shifts during an active drag.
            int dragSpan = Math.Max(1, MaxCelsius - _dragStartPlotMinCelsius);
            int nextTemp = _dragStartCelsius + (int)Math.Round(deltaX * dragSpan / Plot.Width);
            if (snap)
                nextTemp = SnapTemperatureToGrid(nextTemp);
            SetTemperature(Temperatures, SelectedIndex, nextTemp);
        }
        int nextValue = _dragStartValue + (int)Math.Round(deltaY / Plot.Height * MaxYValue);
        if (snap)
            nextValue = SnapToNearestTick(nextValue, GetVisibleValueGridTicks());
        SetPointValue(SelectedIndex, nextValue);
        if (Values[SelectedIndex] == previousValue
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

    protected override void OnMouseRightButtonUp(MouseButtonEventArgs e)
    {
        base.OnMouseRightButtonUp(e);
        int index = HitPoint(e.GetPosition(this));
        if (index < (LockFirstPointAtZero ? 1 : 0) || PointCount <= 1) return;
        PointRemoveRequested?.Invoke(this, index);
        e.Handled = true;
    }

    protected override void OnMouseLeftButtonDown(MouseButtonEventArgs e)
    {
        base.OnMouseLeftButtonDown(e);
        if (!IsEnabled) return;
        Point pos = e.GetPosition(this);
        if (e.ClickCount == 2 && HitPoint(pos) < 0)
        {
            var (tempC, value) = ResolveInsertCoordinates(pos);
            if (LockFirstPointAtZero && Temperatures.Length > 0 && tempC <= Temperatures[0])
            {
                e.Handled = true;
                return;
            }
            PointAddRequested?.Invoke(this, (tempC, value));
            Focus();
            e.Handled = true;
            return;
        }
        if (!BeginPointEdit(pos)) return;
        Focus(); CaptureMouse(); e.Handled = true;
    }

    internal (int TempC, int Value) ResolveInsertCoordinates(Point pos, bool? snapOverride = null)
    {
        bool snap = snapOverride ?? IsGridSnapActive;
        int tempC = XToCelsius(pos.X);
        if (snap)
            tempC = SnapToNearestTick(tempC, GetVisibleTemperatureGridTicks());
        int value = EvaluateEffectiveValueAt(tempC);
        if (snap)
        {
            int floor = RestrictBelowFactory ? FactoryRpmAtTemperature(tempC) : Math.Max(0, MinYValue);
            value = Math.Clamp(SnapToNearestTick(value, GetVisibleValueGridTicks()), floor, EditableMaxYValue);
        }
        return (tempC, value);
    }

    private int EvaluateEffectiveValueAt(int tempC)
    {
        int floor = RestrictBelowFactory ? FactoryRpmAtTemperature(tempC) : Math.Max(0, MinYValue);
        int maxCap = EditableMaxYValue;
        int count = PointCount;
        if (count == 0 || Temperatures.Length < count)
            return floor;

        if (tempC <= Temperatures[0])
            return Math.Clamp(Values[0], floor, maxCap);
        if (tempC >= Temperatures[count - 1])
            return Math.Clamp(Values[count - 1], floor, maxCap);

        for (int i = 1; i < count; i++)
        {
            if (tempC > Temperatures[i]) continue;
            if (!IsLinearCurve)
                return Math.Clamp(Values[i - 1], floor, maxCap);
            int t0 = Temperatures[i - 1];
            int t1 = Temperatures[i];
            double frac = t1 == t0 ? 0.0 : (tempC - t0) / (double)(t1 - t0);
            int interp = (int)Math.Round(Values[i - 1] + (Values[i] - Values[i - 1]) * frac, MidpointRounding.AwayFromZero);
            return Math.Clamp(interp, floor, maxCap);
        }

        return floor;
    }

    protected override void OnMouseMove(MouseEventArgs e)
    {
        base.OnMouseMove(e);
        if (!IsEnabled) { Cursor = Cursors.Arrow; return; }
        if (IsMouseCaptured) DragPoint(e.GetPosition(this));
        else
        {
            int hit = HitPoint(e.GetPosition(this));
            Cursor = hit >= 0 ? Cursors.SizeAll : Cursors.Arrow;
            if (hit != _hoverIndex)
            {
                _hoverIndex = hit;
                InvalidateVisual();
            }
        }
    }

    protected override void OnMouseLeave(MouseEventArgs e)
    {
        base.OnMouseLeave(e);
        if (_hoverIndex != -1)
        {
            _hoverIndex = -1;
            InvalidateVisual();
        }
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
        if (_editingPoint && _dragging && e.Key is Key.LeftShift or Key.RightShift)
        {
            DragPoint(_lastDragPosition);
            return;
        }
        if (e.Key == Key.Escape)
        {
            if (_editingPoint) { EndPointEdit(cancel: true); e.Handled = true; return; }
            if (SelectedIndex >= 0) { SelectedIndex = -1; e.Handled = true; return; }
        }
        if (PointCount == 0 || _editingPoint) return;
        if (e.Key == Key.Delete && SelectedIndex >= (LockFirstPointAtZero ? 1 : 0) && PointCount > 1)
        {
            PointRemoveRequested?.Invoke(this, SelectedIndex);
            e.Handled = true;
            return;
        }
        if (e.Key == Key.Left) SelectedIndex = SelectedIndex < 0 ? 0 : Math.Max(0, SelectedIndex - 1);
        else if (e.Key == Key.Right) SelectedIndex = SelectedIndex < 0 ? 0 : Math.Min(PointCount - 1, SelectedIndex + 1);
        else if (e.Key is Key.Up or Key.Down)
        {
            if (SelectedIndex < 0 || (LockFirstPointAtZero && SelectedIndex == 0)) return;
            int step = UseRpmMode ? 50 : 1;
            SetPointValue(SelectedIndex, Values[SelectedIndex] + (e.Key == Key.Up ? step : -step));
            InvalidateVisual();
            Edited?.Invoke(this, EventArgs.Empty);
        }
        else return;
        e.Handled = true;
    }

    protected override void OnKeyUp(KeyEventArgs e)
    {
        base.OnKeyUp(e);
        if (IsEnabled && _editingPoint && _dragging && e.Key is Key.LeftShift or Key.RightShift)
            DragPoint(_lastDragPosition);
    }
}
