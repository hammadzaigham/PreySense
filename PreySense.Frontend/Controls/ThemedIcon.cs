using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;

namespace PreySense.Frontend.Controls;

public sealed class ThemedIcon : Control
{
    private const double LucideViewBoxSize = 24.0;

    static ThemedIcon()
    {
        ForegroundProperty.OverrideMetadata(typeof(ThemedIcon),
            new FrameworkPropertyMetadata(Brushes.White, FrameworkPropertyMetadataOptions.Inherits | FrameworkPropertyMetadataOptions.AffectsRender));
        UseLayoutRoundingProperty.OverrideMetadata(typeof(ThemedIcon), new FrameworkPropertyMetadata(true));
        SnapsToDevicePixelsProperty.OverrideMetadata(typeof(ThemedIcon), new FrameworkPropertyMetadata(true));
    }

    public static readonly DependencyProperty DataProperty = DependencyProperty.Register(
        nameof(Data), typeof(Geometry), typeof(ThemedIcon),
        new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty StrokeThicknessProperty = DependencyProperty.Register(
        nameof(StrokeThickness), typeof(double), typeof(ThemedIcon),
        new FrameworkPropertyMetadata(1.85, FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty SourceProperty = DependencyProperty.Register(
        nameof(Source), typeof(ImageSource), typeof(ThemedIcon),
        new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender, OnSourceChanged));

    private ImageBrush? _cachedMask;
    private Pen? _cachedPen;
    private Brush? _lastForeground;
    private Color? _lastForegroundColor;
    private double _lastStrokeThickness = double.NaN;
    private MatrixTransform? _cachedTransform;
    private double _lastWidth = double.NaN;
    private double _lastHeight = double.NaN;

    private static void OnSourceChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        var icon = (ThemedIcon)d;
        if (e.NewValue is ImageSource source)
        {
            if (source.CanFreeze && !source.IsFrozen) source.Freeze();
            var brush = new ImageBrush(source) { Stretch = Stretch.Uniform };
            if (brush.CanFreeze) brush.Freeze();
            icon._cachedMask = brush;
        }
        else
        {
            icon._cachedMask = null;
        }
    }

    public Geometry? Data
    {
        get => (Geometry?)GetValue(DataProperty);
        set => SetValue(DataProperty, value);
    }

    public double StrokeThickness
    {
        get => (double)GetValue(StrokeThicknessProperty);
        set => SetValue(StrokeThicknessProperty, value);
    }

    public ImageSource? Source
    {
        get => (ImageSource?)GetValue(SourceProperty);
        set => SetValue(SourceProperty, value);
    }

    protected override void OnRender(DrawingContext drawingContext)
    {
        base.OnRender(drawingContext);
        if (ActualWidth <= 0 || ActualHeight <= 0) return;

        if (Data is { } geometry)
        {
            double scale = Math.Min(ActualWidth / LucideViewBoxSize, ActualHeight / LucideViewBoxSize);
            if (scale <= 0) return;

            double offsetX = (ActualWidth - LucideViewBoxSize * scale) / 2.0;
            double offsetY = (ActualHeight - LucideViewBoxSize * scale) / 2.0;

            var foreground = Foreground;
            var foregroundColor = (foreground as SolidColorBrush)?.Color;
            var strokeThickness = StrokeThickness;
            if (_cachedPen == null || !ReferenceEquals(_lastForeground, foreground) ||
                _lastForegroundColor != foregroundColor || _lastStrokeThickness != strokeThickness)
            {
                _lastForeground = foreground;
                _lastForegroundColor = foregroundColor;
                _lastStrokeThickness = strokeThickness;
                var pen = new Pen(foreground, strokeThickness)
                {
                    StartLineCap = PenLineCap.Round,
                    EndLineCap = PenLineCap.Round,
                    LineJoin = PenLineJoin.Round
                };
                if (pen.CanFreeze) pen.Freeze();
                _cachedPen = pen;
            }

            if (_cachedTransform == null || _lastWidth != ActualWidth || _lastHeight != ActualHeight)
            {
                _lastWidth = ActualWidth;
                _lastHeight = ActualHeight;
                var transform = new MatrixTransform(scale, 0, 0, scale, offsetX, offsetY);
                transform.Freeze();
                _cachedTransform = transform;
            }

            drawingContext.PushTransform(_cachedTransform);
            drawingContext.DrawGeometry(null, _cachedPen, geometry);
            drawingContext.Pop();
            return;
        }

        if (_cachedMask == null) return;

        drawingContext.PushOpacityMask(_cachedMask);
        drawingContext.DrawRectangle(Foreground, null, new Rect(0, 0, ActualWidth, ActualHeight));
        drawingContext.Pop();
    }
}
