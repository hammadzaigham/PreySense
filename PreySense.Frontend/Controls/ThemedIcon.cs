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

            var pen = new Pen(Foreground, StrokeThickness)
            {
                StartLineCap = PenLineCap.Round,
                EndLineCap = PenLineCap.Round,
                LineJoin = PenLineJoin.Round
            };
            if (pen.CanFreeze) pen.Freeze();

            drawingContext.PushTransform(new TranslateTransform(offsetX, offsetY));
            drawingContext.PushTransform(new ScaleTransform(scale, scale));
            drawingContext.DrawGeometry(null, pen, geometry);
            drawingContext.Pop();
            drawingContext.Pop();
            return;
        }

        if (_cachedMask == null) return;

        drawingContext.PushOpacityMask(_cachedMask);
        drawingContext.DrawRectangle(Foreground, null, new Rect(0, 0, ActualWidth, ActualHeight));
        drawingContext.Pop();
    }
}
